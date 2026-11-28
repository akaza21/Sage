/**
 * ChatSurface on its real ACP projection and action hooks. Only the native
 * side is faked: Rust's `get_acp_chat_page` replies and its projection
 * change events, through the shared IPC fake.
 */
import {
  act,
  cleanup,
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

import { clearAcpProjectionRegistry } from "../../app/acpProjectionRegistry";
import {
  clearAgentChatOwner,
  pinAgentChatOwner,
} from "../../app/agentChatOwner";
import { useSessionAccessModeStore } from "../../app/sessionAccessModeStore";
import { useWorkbenchStore } from "../../app/store";
import {
  agentSessionFixture,
  capabilitySetFixture,
} from "../../domain/acpProjection.fixture";
import type { WorkbenchTab } from "../../domain/workbench";
import { ACP_PROJECTION_CHANGED_EVENT } from "../../services/acpDesktop";
import { fakeNativeEachTest } from "../../test/fakeNative";
import { settleLazyModules } from "../../test/settleLazyModules";
import { preloadSearchablePicker } from "../../ui/searchablePickerLoad";
import { resetHarnessSignInForTest } from "../harness/harnessSignIn";
import { ChatSurface } from "./ChatSurface";
// Chunks the approval test loads lazily, evaluated with the file so a cold
// import does not run inside a one-second query.
import "./acp/AcpChatPresentation";
import "./acp/PermissionPrompt";

beforeAll(() => preloadSearchablePicker());

const native = fakeNativeEachTest();
const initialState = useWorkbenchStore.getState();
const nativeReadOnly = [
  {
    id: "readOnly" as const,
    label: "Read-only",
    description: "Read workspace files; no writes or network.",
    fallback: true,
  },
];

type Item = Record<string, unknown>;
/** What Rust answers to `get_acp_chat_page`, per chat. */
const pages = new Map<string, Record<string, unknown>>();

function item(id: string, fields: Item): Item {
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
    ...fields,
  };
}

/** A bounded native page with one Turn (running by default) holding `items`. */
function chatPage(
  chatId: string,
  revision: number,
  items: Item[],
  state: "running" | "completed" = "running",
) {
  return {
    projectId: "project-a",
    chatId,
    title: "Durable chat",
    projectionRevision: String(revision),
    currentSessionId: "session-a",
    sessions: [
      agentSessionFixture({
        bindingId: "codex-app-server" as never,
        state: "active",
        residency: "hot",
        runtimeEpoch: "1" as never,
        capabilities: capabilitySetFixture({ closeSession: true }),
      }),
    ],
    turns: [
      {
        id: "turn-a",
        sessionId: "session-a",
        runtimeEpoch: "1",
        ordinal: 0,
        state,
        revision: String(revision),
        createdAt: 1,
        updatedAt: 1,
        terminalAt: state === "completed" ? 2 : null,
        items: items.map((entry) => ({ ...entry, chatId })),
        activities: [],
      },
    ],
    nextCursor: null,
  };
}

const answer = item("item-answer", {
  kind: "text",
  toolState: null,
  payload: { role: "assistant", text: "Here is the plan." },
});

function permission(state: "received" | "declinePending") {
  return item("item-permission", {
    kind: "permissionRequest",
    lifecycle: "streaming",
    terminalAt: null,
    toolState: "waitingForApproval",
    payload: {
      requestId: "request-a",
      state,
      label: "Permission request",
      summary: "curl.exe https://example.com",
      offeredOptionKinds: ["allow_once", "allow_always", "reject_once"],
      category: "execute",
      reason: "May I retry the network check outside the sandbox?",
    },
  });
}

/** Rust's page for `chatId` changed: publish it and notify listeners. */
async function changePage(chatId: string, page: Record<string, unknown>) {
  pages.set(chatId, page);
  await act(async () => {
    native.emit(ACP_PROJECTION_CHANGED_EVENT, {
      projectId: "project-a",
      chatId,
      sessionId: "session-a",
      projectionRevision: page.projectionRevision,
    });
  });
}

/** chat-a open in its project, its only Turn completed. */
function openCompletedChat() {
  pages.set("chat-a", chatPage("chat-a", 2, [answer], "completed"));
  useWorkbenchStore.setState({
    project: { id: "project-a", name: "A", roots: [] },
    tabs: [chatTab("chat-a", 0)],
    activeTabId: "chat-a",
    composerText: "",
  });
}

const chatTab = (id: string, position: number): WorkbenchTab => ({
  id,
  kind: "chat",
  title: id,
  position,
  pinned: false,
  dirty: false,
});

beforeEach(() => {
  pages.clear();
  native.handle("get_acp_chat_page", ({ request }) => {
    const { chatId } = request as { chatId: string };
    const page = pages.get(chatId);
    if (!page) throw { kind: "rejected", message: "No such chat." };
    return page;
  });
  useSessionAccessModeStore.setState({ modes: {}, ready: true, error: null });
  // jsdom has no layout scrolling (a platform edge).
  Element.prototype.scrollIntoView = vi.fn();
  Element.prototype.scrollTo = vi.fn();
  useWorkbenchStore.setState({
    harnesses: [
      {
        id: "codex",
        name: "Codex",
        description: "ACP",
        installState: "available",
        source: "builtIn",
        accountModelDiscovery: true,
        transport: "acp",
        bindingId: "codex-app-server",
        accessModes: nativeReadOnly,
      },
    ],
    selectedHarnessId: "codex",
    harnessDiscoveryPhase: "ready",
    harnessDiscoveryError: null,
  });
});

afterEach(() => {
  cleanup();
  resetHarnessSignInForTest();
  useWorkbenchStore.setState(initialState, true);
  clearAcpProjectionRegistry();
  clearAgentChatOwner();
  vi.unstubAllGlobals();
});

describe("ChatSurface approval slot", () => {
  it("replaces the composer with the pending approval and returns the draft after it settles", async () => {
    pages.set("chat-a", chatPage("chat-a", 2, [answer]));
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      tabs: [chatTab("chat-a", 0)],
      activeTabId: "chat-a",
    });
    render(<ChatSurface chatId="chat-a" />);
    expect(await screen.findByText("Here is the plan.")).toBeVisible();
    fireEvent.change(screen.getByRole("combobox", { name: "Message agent" }), {
      target: { value: "keep this draft" },
    });
    expect(screen.getByRole("combobox", { name: "Message agent" })).toHaveValue(
      "keep this draft",
    );
    await changePage(
      "chat-a",
      chatPage("chat-a", 3, [answer, permission("received")]),
    );
    await settleLazyModules();
    // Until its chunk loads, the slot shows a loading prompt with only a
    // fallback Deny; wait for the loaded prompt, which offers Allow once.
    const allowOnce = await screen.findByRole("button", { name: /Allow once/ });
    const prompt = allowOnce.closest<HTMLElement>('[role="group"]')!;
    expect(prompt).toHaveAccessibleName("Permission request");
    expect(within(prompt).getByRole("button", { name: /Deny/ })).toBeVisible();
    expect(
      within(prompt).getByRole("button", { name: /Allow once/ }),
    ).not.toHaveFocus();
    expect(within(prompt).getByRole("status")).toHaveTextContent(
      "Approval needed: Allow this command?",
    );
    expect(
      screen.queryByRole("combobox", { name: "Message agent" }),
    ).toBeNull();
    expect(document.querySelector("form.composer")).toHaveAttribute("hidden");
    expect(
      document.querySelector(
        ".message-list [data-acp-item-id='item-permission']",
      ),
    ).toBeNull();

    await changePage(
      "chat-a",
      chatPage("chat-a", 4, [answer, permission("declinePending")]),
    );
    expect(
      await screen.findByRole("combobox", { name: "Message agent" }),
    ).toHaveValue("keep this draft");
    expect(screen.queryByRole("button", { name: /Allow once/ })).toBeNull();
    expect(
      screen.getByRole("combobox", { name: "Message agent" }),
    ).toHaveFocus();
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
  const liveAnnouncements = () =>
    document.querySelectorAll('[data-acp-announcement]:not([aria-live="off"])');

  beforeEach(() => {
    pages.set("chat-a", chatPage("chat-a", 2, [answer]));
    pages.set("chat-b", chatPage("chat-b", 2, [answer]));
    pinAgentChatOwner("chat-a");
  });

  it("keeps one announcement pair when two ACP panes are mounted", async () => {
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      tabs: [chatTab("chat-a", 0), chatTab("chat-b", 1)],
      activeTabId: "chat-a",
    });
    render(
      <>
        <ChatSurface chatId="chat-a" />
        <ChatSurface chatId="chat-b" />
      </>,
    );
    expect(await screen.findAllByText("Here is the plan.")).toHaveLength(2);
    expect(liveAnnouncements()).toHaveLength(2);
  });

  it("keeps the pinned Agent chat as a11y owner when a File tab is active", async () => {
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      tabs: [
        chatTab("chat-a", 0),
        chatTab("chat-b", 1),
        {
          id: "file:main",
          kind: "file",
          title: "main.ts",
          position: 2,
          pinned: false,
          dirty: false,
          resource: { rootId: "root-a", relativePath: "src/main.ts" },
        },
      ],
      activeTabId: "file:main",
    });
    render(
      <>
        <ChatSurface chatId="chat-a" />
        <ChatSurface chatId="chat-b" />
      </>,
    );
    expect(await screen.findAllByText("Here is the plan.")).toHaveLength(2);
    expect(liveAnnouncements()).toHaveLength(2);
    expect(announcementCountInChat("chat-a")).toBe(2);
    expect(announcementCountInChat("chat-b")).toBe(0);
  });
});

describe("ChatSurface embedded chrome", () => {
  it("leaves the session title to the pane header instead of repeating it as a tab", () => {
    useWorkbenchStore.setState({
      tabs: [{ ...chatTab("chat-a", 0), title: "Chat: Review" }],
      activeTabId: "chat-a",
    });
    render(<ChatSurface chatId="chat-a" />);

    expect(screen.queryByRole("tab")).toBeNull();
    expect(screen.queryByText("Sage workbench")).toBeNull();
    expect(screen.queryByText("Persistent agent session")).toBeNull();
  });

  it("does not restore embedded chrome when a stored title is invalid", () => {
    useWorkbenchStore.setState({
      tabs: [{ ...chatTab("chat-bad", 0), title: "Chat: bad\ntitle" }],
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
      tabs: [{ ...chatTab("chat-hotkey", 0), title: "Chat: Hotkey" }],
      activeTabId: "chat-hotkey",
      harnesses: [
        {
          id: "sage-simulator",
          name: "Simulator",
          description: "Development",
          installState: "available",
          source: "development",
          accountModelDiscovery: false,
          transport: "legacySimulator",
          bindingId: null,
        },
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
    expect(composer).toHaveAttribute("placeholder", "Do anything");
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
        {
          id: "codex",
          name: "Codex",
          description: "ACP",
          installState: "notInstalled",
          source: "builtIn",
          accountModelDiscovery: true,
          transport: "acp",
          bindingId: "codex-app-server",
          accessModes: nativeReadOnly,
        },
      ],
      selectedHarnessId: "codex",
    });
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
    pages.set(chatId, chatPage(chatId, 2, [answer]));
    useWorkbenchStore.setState({
      tabs: [
        {
          id: chatId,
          kind: "chat",
          title: "Context",
          position: 0,
          pinned: true,
          dirty: false,
        },
      ],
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
  it("keeps the composer hook order when speech support disappears", async () => {
    openCompletedChat();
    class FakeRecognition {}
    vi.stubGlobal("webkitSpeechRecognition", FakeRecognition);
    const view = render(<ChatSurface chatId="chat-a" />);
    await screen.findByText("Here is the plan.");
    expect(
      screen.getByRole("button", { name: "Start dictation" }),
    ).toBeVisible();
    vi.stubGlobal("webkitSpeechRecognition", undefined);
    expect(() => view.rerender(<ChatSurface chatId="chat-a" />)).not.toThrow();
    expect(
      screen.getByRole("button", { name: "Voice input unavailable" }),
    ).toBeDisabled();
  });

  it("keeps the microphone affordance visible when speech recognition is unavailable", async () => {
    openCompletedChat();
    vi.stubGlobal("SpeechRecognition", undefined);
    vi.stubGlobal("webkitSpeechRecognition", undefined);
    render(<ChatSurface chatId="chat-a" />);
    await screen.findByText("Here is the plan.");
    expect(
      screen.getByRole("button", { name: "Voice input unavailable" }),
    ).toBeDisabled();
  });
  it("cancels active dictation on a chat switch and ignores late speech", async () => {
    useWorkbenchStore.setState({
      harnesses: [
        {
          id: "sage-simulator",
          name: "Simulator",
          description: "Development",
          installState: "available",
          source: "development",
          accountModelDiscovery: false,
          transport: "legacySimulator",
          bindingId: null,
        },
      ],
      selectedHarnessId: "sage-simulator",
      composerText: "",
      tabs: [
        {
          id: "chat-a",
          kind: "chat",
          title: "A",
          position: 0,
          pinned: false,
          dirty: false,
        },
        {
          id: "chat-b",
          kind: "chat",
          title: "B",
          position: 1,
          pinned: false,
          dirty: false,
        },
      ],
      activeTabId: "chat-a",
    });
    class FakeRecognition {
      static current: FakeRecognition;
      onresult: ((event: unknown) => void) | null = null;
      onerror: ((event: unknown) => void) | null = null;
      onend: (() => void) | null = null;
      start = vi.fn();
      stop = vi.fn();
      abort = vi.fn();
      constructor() {
        FakeRecognition.current = this;
      }
    }
    vi.stubGlobal("webkitSpeechRecognition", FakeRecognition);
    render(<ChatSurface />);
    fireEvent.click(screen.getByRole("button", { name: "Start dictation" }));
    await screen.findByRole("button", { name: "Stop dictation" });
    const listening = FakeRecognition.current;
    expect(listening.start).toHaveBeenCalledOnce();
    act(() =>
      useWorkbenchStore.setState({
        activeTabId: "chat-b",
        composerText: "Second draft",
      }),
    );
    expect(listening.abort).toHaveBeenCalledOnce();
    act(() =>
      listening.onresult?.({
        resultIndex: 0,
        results: [{ isFinal: true, 0: { transcript: " late speech" } }],
      }),
    );
    expect(useWorkbenchStore.getState().composerText).toBe("Second draft");
  });

  it("aborts active dictation on unmount and ignores late speech", async () => {
    useWorkbenchStore.setState({
      harnesses: [
        {
          id: "sage-simulator",
          name: "Simulator",
          description: "Development",
          installState: "available",
          source: "development",
          accountModelDiscovery: false,
          transport: "legacySimulator",
          bindingId: null,
        },
      ],
      selectedHarnessId: "sage-simulator",
      composerText: "",
    });
    class FakeRecognition {
      static current: FakeRecognition;
      onresult: ((event: unknown) => void) | null = null;
      onerror: ((event: unknown) => void) | null = null;
      onend: (() => void) | null = null;
      start = vi.fn();
      stop = vi.fn();
      abort = vi.fn();
      constructor() {
        FakeRecognition.current = this;
      }
    }
    vi.stubGlobal("webkitSpeechRecognition", FakeRecognition);
    const view = render(<ChatSurface />);
    fireEvent.click(screen.getByRole("button", { name: "Start dictation" }));
    await screen.findByRole("button", { name: "Stop dictation" });
    const listening = FakeRecognition.current;
    expect(listening.start).toHaveBeenCalledOnce();
    act(() => useWorkbenchStore.setState({ composerText: "Draft" }));
    view.unmount();
    expect(listening.abort).toHaveBeenCalledOnce();
    act(() =>
      listening.onresult?.({
        resultIndex: 0,
        results: [{ isFinal: true, 0: { transcript: " late speech" } }],
      }),
    );
    expect(useWorkbenchStore.getState().composerText).toBe("Draft");
  });

  it("shows dictation only when supported and adds final speech to the draft", async () => {
    useWorkbenchStore.setState({
      harnesses: [
        {
          id: "sage-simulator",
          name: "Simulator",
          description: "Development",
          installState: "available",
          source: "development",
          accountModelDiscovery: false,
          transport: "legacySimulator",
          bindingId: null,
        },
      ],
      selectedHarnessId: "sage-simulator",
      composerText: "",
      tabs: [
        {
          id: "chat-a",
          kind: "chat",
          title: "Chat",
          position: 0,
          pinned: false,
          dirty: false,
        },
      ],
      activeTabId: "chat-a",
    });
    const view = render(<ChatSurface />);
    expect(
      screen.queryByRole("button", { name: "Start dictation" }),
    ).toBeNull();

    class FakeRecognition {
      static current: FakeRecognition;
      onresult: ((event: unknown) => void) | null = null;
      onerror: ((event: unknown) => void) | null = null;
      onend: (() => void) | null = null;
      start = vi.fn();
      stop = vi.fn();
      abort = vi.fn();
      constructor() {
        FakeRecognition.current = this;
      }
    }
    vi.stubGlobal("webkitSpeechRecognition", FakeRecognition);
    view.rerender(<ChatSurface />);
    const mic = screen.getByRole("button", { name: "Start dictation" });
    const mouseDown = createEvent.mouseDown(mic);
    fireEvent(mic, mouseDown);
    expect(mouseDown.defaultPrevented).toBe(true);
    expect(mic).toHaveAttribute(
      "title",
      expect.stringMatching(/online service/i),
    );
    fireEvent.click(mic);
    await screen.findByRole("button", { name: "Stop dictation" });
    expect(FakeRecognition.current.start).toHaveBeenCalledOnce();
    fireEvent.change(screen.getByRole("combobox", { name: "Message agent" }), {
      target: { value: "Start" },
    });
    act(() =>
      FakeRecognition.current.onresult?.({
        resultIndex: 0,
        results: [{ isFinal: true, 0: { transcript: " hello world" } }],
      }),
    );
    expect(useWorkbenchStore.getState().composerText).toBe("Start hello world");
    expect(
      screen.getByRole("button", { name: "Stop dictation" }),
    ).toBeVisible();
    expect(mic).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(screen.getByRole("button", { name: "Stop dictation" }));
    expect(FakeRecognition.current.stop).toHaveBeenCalledOnce();
    expect(useWorkbenchStore.getState().composerText).toBe("Start hello world");
    expect(screen.getByRole("button", { name: "Send message" })).toBeVisible();
    fireEvent.change(screen.getByRole("combobox", { name: "Message agent" }), {
      target: { value: "" },
    });
    expect(
      screen.getByRole("button", { name: "Start dictation" }),
    ).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "Start dictation" }));
    await screen.findByRole("button", { name: "Stop dictation" });
    fireEvent.change(screen.getByRole("combobox", { name: "Message agent" }), {
      target: { value: "Start hello world" },
    });
    const disabling = FakeRecognition.current;
    useWorkbenchStore.setState({ projectTransitioning: true });
    view.rerender(<ChatSurface />);
    await waitFor(() => expect(disabling.abort).toHaveBeenCalledOnce());
    act(() =>
      disabling.onresult?.({
        resultIndex: 0,
        results: [{ isFinal: true, 0: { transcript: " ignored" } }],
      }),
    );
    expect(useWorkbenchStore.getState().composerText).toBe("Start hello world");
    useWorkbenchStore.setState({
      projectTransitioning: false,
      composerText: "",
    });
    view.rerender(<ChatSurface />);
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Start dictation" }),
      ).toBeVisible(),
    );
    fireEvent.click(screen.getByRole("button", { name: "Start dictation" }));
    await screen.findByRole("button", { name: "Stop dictation" });
    fireEvent.change(screen.getByRole("combobox", { name: "Message agent" }), {
      target: { value: "Start hello world" },
    });
    const previous = FakeRecognition.current;
    act(() =>
      previous.onresult?.({
        resultIndex: 0,
        results: [{ isFinal: true, 0: { transcript: "😀".repeat(5000) } }],
      }),
    );
    expect(useWorkbenchStore.getState().composerText).toBe("Start hello world");
    expect(screen.getByRole("alert")).toHaveTextContent(/too long/i);
    view.rerender(<ChatSurface chatId="chat-b" />);
    expect(previous.abort).toHaveBeenCalledOnce();
    act(() =>
      previous.onresult?.({
        resultIndex: 0,
        results: [{ isFinal: true, 0: { transcript: " late" } }],
      }),
    );
    expect(useWorkbenchStore.getState().composerText).toBe("Start hello world");
    act(() => useWorkbenchStore.setState({ composerText: "" }));
    view.rerender(<ChatSurface />);
    fireEvent.click(screen.getByRole("button", { name: "Start dictation" }));
    await screen.findByRole("button", { name: "Stop dictation" });
    fireEvent.change(screen.getByRole("combobox", { name: "Message agent" }), {
      target: { value: "Start hello world" },
    });
    const sending = FakeRecognition.current;
    fireEvent.submit(
      screen.getByRole("button", { name: "Stop dictation" }).closest("form")!,
    );
    expect(sending.abort).toHaveBeenCalledOnce();
    const sentDraft = useWorkbenchStore.getState().composerText;
    act(() =>
      sending.onresult?.({
        resultIndex: 0,
        results: [{ isFinal: true, 0: { transcript: " stale" } }],
      }),
    );
    expect(useWorkbenchStore.getState().composerText).toBe(sentDraft);
  });
  it("omits an inert plus action when no context chips are attached", async () => {
    const chatId = "chat-empty-context";
    pages.set(chatId, chatPage(chatId, 2, [answer]));
    useWorkbenchStore.setState({
      tabs: [
        {
          id: chatId,
          kind: "chat",
          title: "Context",
          position: 0,
          pinned: true,
          dirty: false,
        },
      ],
      activeTabId: chatId,
      project: { id: "project-a", name: "A", roots: [] },
    });

    render(<ChatSurface chatId={chatId} />);
    await screen.findByText("Here is the plan.");

    expect(document.querySelector(".composer__attachment-row")).toBeNull();
    expect(screen.queryByLabelText("Composer actions")).toBeNull();
    // The running turn leaves "+" for attaching to a queued follow-up.
    fireEvent.click(screen.getByRole("button", { name: "Composer options" }));
    expect(
      await screen.findByRole("menuitem", { name: "Attach" }),
    ).toBeInTheDocument();
  });

  it("shows Working for nonterminal ACP turns but hides it during project transition", async () => {
    pages.set("chat-a", chatPage("chat-a", 2, [answer]));
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "A", roots: [] },
      tabs: [chatTab("chat-a", 0)],
      activeTabId: "chat-a",
    });
    render(<ChatSurface />);
    expect(await screen.findByText("1 Working")).toBeVisible();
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
