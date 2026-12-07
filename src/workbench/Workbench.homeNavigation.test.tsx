import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useWorkbenchStore } from "../app/store";
import { getWorkbenchPorts } from "../ports/workbenchRuntime";
import { resetBrowserDesktopForTests } from "../../tests/ui/simulator/browserDesktop";
import { settleLazyModules } from "../test/settleLazyModules";
import { useAgentSettingsState } from "../shared/state/agentSettingsState";
import { Workbench } from "./Workbench";
import { LeftSidebar } from "./LeftSidebar";
import { AgentCollapsedNavigation } from "./AgentCollapsedNavigation";
import { acpDesktop } from "../services/acpDesktop";
import type { AcpChatPage } from "../domain/acp";
import { agentSessionFixture } from "../domain/acpProjection.fixture";
import { useSideChatState } from "../shared/state/sideChatState";
import { clearAcpProjectionRegistry } from "../app/acpProjectionRegistry";
import { emptyChatOwnershipEntry } from "../app/chatOwnershipProjection";
import { AgentCenterKeeper } from "./WorkbenchContinuity";
import * as workspaceNotify from "../app/workspaceNotifyLifecycle";
import { browserSnapshot } from "../../tests/ui/simulator/browserWorkspaceFixture";
import { durableChatIds } from "../../tests/ui/simulator/browserChatState";

const initialState = useWorkbenchStore.getState();
const ports = getWorkbenchPorts();

it("sends a private chat when continuity runs during a fresh-profile New chat open", async () => {
  Object.assign(browserSnapshot, {
    project: null,
    projects: [],
    unscopedChats: [],
    tabs: [],
    archivedChats: [],
    activeTabId: null,
    selectedRootId: null,
    selectedResource: null,
    messages: [],
    sessionId: null,
  });
  durableChatIds.clear();
  await useWorkbenchStore.getState().initialize();
  let releaseBinding!: () => void;
  let bindingStarted!: () => void;
  const started = new Promise<void>((resolve) => (bindingStarted = resolve));
  const binding = new Promise<void>((resolve) => (releaseBinding = resolve));
  vi.spyOn(
    workspaceNotify,
    "bindWorkspaceNotifyFromState",
  ).mockImplementationOnce(async () => {
    bindingStarted();
    await binding;
  });
  render(<AgentCenterKeeper windowMode="agent" />);
  let opening!: Promise<unknown>;
  await act(async () => {
    opening = useWorkbenchStore.getState().openNewChatDraft();
    await started;
  });
  try {
    // Projection is available to the mounted keeper before the open resumes.
    expect(useWorkbenchStore.getState().project?.name).toBe("Local");
    expect(useWorkbenchStore.getState().projectTransitioning).toBe(false);
    await settleLazyModules();
  } finally {
    await act(async () => {
      releaseBinding();
      await opening;
    });
  }
  expect(useWorkbenchStore.getState().newChatDraft?.targetProjectId).toBeNull();
  expect(durableChatIds.size).toBe(0);
  await act(async () => {
    const state = useWorkbenchStore.getState();
    useWorkbenchStore.setState({
      harnesses: [
        {
          id: "sage-simulator",
          name: "Fixture ACP",
          description: "Draft initialization fixture",
          source: "builtIn",
          transport: "acp",
          installState: "available",
          bindingId: "fixture-binding",
          accountModelDiscovery: false,
        },
      ],
    });
    await state.selectDraftHarness("sage-simulator");
    state.updateNewChatDraft({ text: "First private prompt" });
    await state.sendNewChatDraft();
  });
  const sent = useWorkbenchStore.getState();
  expect(sent.error).toBeNull();
  expect(sent.project?.isInternal).toBe(true);
  expect(sent.composerText).toBe("First private prompt");
  expect(durableChatIds.size).toBe(1);
});

beforeEach(async () => {
  localStorage.clear();
  resetBrowserDesktopForTests();
  useWorkbenchStore.setState(initialState, true);
  vi.stubGlobal("innerWidth", 1800);
  vi.stubGlobal(
    "matchMedia",
    vi.fn(() => ({
      matches: false,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    })),
  );
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  await useWorkbenchStore.getState().initialize();
});

afterEach(() => {
  clearAcpProjectionRegistry();
  useSideChatState.setState({ sides: [], pairedId: null });
  useAgentSettingsState.getState().close();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  useWorkbenchStore.setState(initialState, true);
  resetBrowserDesktopForTests();
  localStorage.clear();
});

it("refocuses the unsent draft scoped to the active project through the sidebar New chat button", async () => {
  render(<Workbench />);
  await settleLazyModules();
  const activeProject = useWorkbenchStore.getState().project!;
  const sidebar = screen.getByRole("complementary", {
    name: "Projects and chats",
  });
  const newChat = within(sidebar).getByRole("button", { name: "New chat" });
  fireEvent.click(newChat);
  await settleLazyModules();
  const locationGroup = () =>
    screen.getByRole("group", { name: "Chat location" });
  expect(
    within(locationGroup()).getByRole("button", {
      name: `Project: ${activeProject.name}`,
    }),
  ).toBeVisible();
  const composer = screen.getByRole("combobox", { name: "Message agent" });
  fireEvent.change(composer, { target: { value: "Keep my unsent prompt" } });
  act(() =>
    useWorkbenchStore.getState().updateNewChatDraft({
      access: "fullAccess",
      effort: "high",
    }),
  );
  const draft = useWorkbenchStore.getState().newChatDraft;
  newChat.focus();
  fireEvent.click(newChat);
  await settleLazyModules();
  expect(composer).toHaveFocus();
  expect(composer).toHaveValue("Keep my unsent prompt");
  expect(useWorkbenchStore.getState().newChatDraft).toEqual({
    ...draft,
    targetProjectId: activeProject.id,
  });
  expect(
    within(locationGroup()).getByRole("button", {
      name: `Project: ${activeProject.name}`,
    }),
  ).toBeVisible();
});

it("restores Files with collapsed navigation when split space returns and lets navigation reclaim the space", async () => {
  render(<Workbench />);
  await settleLazyModules();
  fireEvent.click(
    screen.getByRole("button", { name: "Hide projects and chats" }),
  );
  fireEvent.click(screen.getByRole("button", { name: /Show files & preview/ }));
  await settleLazyModules();
  const composer = screen.getByRole("combobox", { name: "Message agent" });
  composer.focus();
  await act(async () => {
    vi.stubGlobal("innerWidth", 700);
    window.dispatchEvent(new Event("resize"));
    await new Promise<void>((resolve) =>
      requestAnimationFrame(() => resolve()),
    );
  });
  expect(screen.queryByRole("dialog", { name: "Files & preview" })).toBeNull();
  expect(
    screen.queryByRole("complementary", { name: "Files & preview" }),
  ).toBeNull();
  expect(composer).toHaveFocus();
  await act(async () => {
    vi.stubGlobal("innerWidth", 800);
    window.dispatchEvent(new Event("resize"));
    await new Promise<void>((resolve) =>
      requestAnimationFrame(() => resolve()),
    );
  });
  await settleLazyModules();
  expect(
    screen.getByRole("complementary", { name: "Files & preview" }),
  ).toBeVisible();
  fireEvent.click(
    screen.getByRole("button", { name: "Show projects and chats" }),
  );
  await settleLazyModules();
  expect(
    screen.getByRole("button", { name: "Hide projects and chats" }),
  ).toBeVisible();
  expect(
    screen.queryByRole("complementary", { name: "Files & preview" }),
  ).toBeNull();
  expect(composer).toBeVisible();
});

// Under 800px the panel auto-hides, so only the icon rail sits beside the
// resource overlay.
it("shortcut dismisses the resource overlay before focusing the draft, while Home keeps the active chat", async () => {
  vi.stubGlobal("innerWidth", 700);
  const before = await ports.project.getBootstrapSnapshot();
  const create = vi.spyOn(ports.chat, "createChat");
  render(<Workbench />);
  await settleLazyModules();
  const composer = screen.getByRole("combobox", { name: "Message agent" });
  fireEvent.change(composer, { target: { value: "Overlay draft" } });
  fireEvent.click(screen.getByRole("button", { name: /Show files & preview/ }));
  const resources = screen.getByRole("dialog", { name: "Files & preview" });
  expect(resources).not.toHaveAttribute("aria-modal");
  expect(composer.closest(".center-region")).toHaveAttribute("inert");
  const home = await screen.findByRole("button", { name: "Home" });
  expect(home.closest("aside")).not.toHaveAttribute("inert");
  fireEvent.click(home);
  await settleLazyModules();
  expect(composer).toBeInTheDocument();
  expect(composer).toHaveValue("Overlay draft");
  fireEvent.keyDown(window, { key: "n", ctrlKey: true });
  await settleLazyModules();
  expect(screen.queryByRole("dialog", { name: "Files & preview" })).toBeNull();
  expect(composer).not.toBeInTheDocument();
  const draft = screen.getByRole("combobox", { name: "Message agent" });
  expect(draft).toHaveFocus();
  expect(draft).toHaveValue("");
  expect(
    screen.getByRole("heading", { name: "What should we work on?" }),
  ).toBeVisible();
  expect(await ports.project.getBootstrapSnapshot()).toEqual(before);
  expect(create).not.toHaveBeenCalled();
});

it.each(["approval", "disabled"] as const)(
  "Home focuses the visible current Chat region when its composer is %s",
  async (unavailable) => {
    const before = await ports.project.getBootstrapSnapshot();
    const chatId = before.activeTabId!;
    const create = vi.spyOn(ports.chat, "createChat");
    useWorkbenchStore.setState({
      chatUiById: {
        [chatId]: {
          ...emptyChatOwnershipEntry(),
          composerText: "Preserved draft",
          sending: unavailable === "disabled",
        },
      },
    });
    if (unavailable === "disabled")
      useWorkbenchStore.setState((state) => ({
        harnesses: state.harnesses.map((harness) => ({
          ...harness,
          installState: "unavailable",
        })),
      }));
    if (unavailable === "approval") {
      const page = {
        projectId: before.project!.id,
        chatId,
        title: "Preserved Chat",
        projectionRevision: "1",
        currentSessionId: "session-a",
        sessions: [
          agentSessionFixture({
            bindingId: "codex-app-server" as never,
            runtimeEpoch: "1" as never,
          }),
        ],
        turns: [
          {
            id: "turn-home",
            sessionId: "session-a",
            runtimeEpoch: "1",
            ordinal: 0,
            state: "waitingApproval",
            revision: "1",
            createdAt: 1,
            updatedAt: 1,
            terminalAt: null,
            activities: [],
            browserOperations: [],
            browserOperationsCollapsed: 0,
            items: [
              {
                id: "permission-home",
                projectId: before.project!.id,
                chatId,
                sessionId: "session-a",
                turnId: "turn-home",
                runtimeEpoch: "1",
                ordinal: 0,
                origin: "primary",
                activityId: null,
                lifecycle: "streaming",
                revision: "1",
                createdAt: 1,
                updatedAt: 1,
                terminalAt: null,
                kind: "permissionRequest",
                toolState: "waitingForApproval",
                payload: {
                  requestId: "request-home",
                  state: "received",
                  label: "Permission request",
                  summary: "Run command",
                  offeredOptionKinds: ["allow_once", "reject_once"],
                  category: "execute",
                },
              },
            ],
          },
        ],
        nextCursor: null,
      } as unknown as AcpChatPage;
      vi.spyOn(acpDesktop, "getChatPage").mockResolvedValue(page);
      useWorkbenchStore.setState({
        harnesses: [
          {
            id: "codex",
            name: "Codex",
            description: "ACP",
            transport: "acp",
            bindingId: "codex-app-server",
            installState: "available",
            source: "builtIn",
            accountModelDiscovery: true,
          },
        ],
        selectedHarnessId: "codex",
        chatUiById: {
          [chatId]: {
            ...emptyChatOwnershipEntry(),
            composerText: "Preserved draft",
            harnessId: "codex",
          },
        },
      });
    }
    render(<Workbench />);
    await settleLazyModules();
    if (unavailable === "approval") {
      expect(
        await screen.findByRole("group", { name: "Permission request" }),
      ).toBeVisible();
      // The approval card sits above the composer, which stays mounted.
      expect(
        screen.getByRole("combobox", { name: "Message agent" }),
      ).toBeInTheDocument();
    } else {
      expect(
        screen.getByRole("combobox", { name: "Message agent" }),
      ).toBeDisabled();
    }
    const pane = screen.getByRole("region", { name: /^Chat pane / });
    const home = screen.getByRole("button", { name: "Home" });
    home.focus();
    fireEvent.click(home);
    await settleLazyModules();
    expect(pane).toBeInTheDocument();
    expect(useWorkbenchStore.getState().newChatDraft).toBeNull();
    expect(useWorkbenchStore.getState().activeTabId).toBe(chatId);
    expect(useWorkbenchStore.getState().chatUiById[chatId]?.composerText).toBe(
      "Preserved draft",
    );
    expect(await ports.project.getBootstrapSnapshot()).toEqual(before);
    expect(create).not.toHaveBeenCalled();
    if (unavailable === "disabled") {
      fireEvent.keyDown(window, { key: "n", ctrlKey: true });
      await settleLazyModules();
      expect(
        screen.getByRole("region", { name: "New chat draft" }),
      ).toHaveFocus();
      fireEvent.click(
        screen.getByRole("button", { name: "Harness and model" }),
      );
      const picker = await screen.findByRole("dialog", {
        name: "Harness and model",
      });
      expect(await within(picker).findByRole("alert")).toHaveTextContent(
        "Choose a harness.",
      );
      expect(
        within(picker).getByRole("button", { name: "Open Settings" }),
      ).toBeEnabled();
    }
  },
);

it.each(["parent", "side"] as const)(
  "Home keeps split ownership when the focused %s composer is unavailable",
  async (owner) => {
    const parentId = useWorkbenchStore.getState().activeTabId!;
    await useWorkbenchStore.getState().createChat();
    const sideId = useWorkbenchStore.getState().activeTabId!;
    const focusedId = owner === "parent" ? parentId : sideId;
    await useWorkbenchStore.getState().activateTab(focusedId);
    const before = await ports.project.getBootstrapSnapshot();
    const create = vi.spyOn(ports.chat, "createChat");
    useSideChatState.setState({
      sides: [
        { id: sideId, parentChatId: parentId, projectId: before.project!.id },
      ],
      pairedId: sideId,
    });
    useWorkbenchStore.setState((state) => ({
      harnesses: [
        ...state.harnesses,
        {
          ...state.harnesses[0]!,
          id: "fixture-unavailable",
          installState: "unavailable",
        },
      ],
      chatUiById: {
        [parentId]: {
          ...emptyChatOwnershipEntry(),
          composerText: "Parent draft",
          harnessId:
            owner === "parent"
              ? "fixture-unavailable"
              : state.selectedHarnessId,
        },
        [sideId]: {
          ...emptyChatOwnershipEntry(),
          composerText: "Side draft",
          harnessId:
            owner === "side" ? "fixture-unavailable" : state.selectedHarnessId,
        },
      },
    }));
    render(<Workbench />);
    await settleLazyModules();
    const panes = screen.getAllByRole("region", { name: /^Chat pane / });
    expect(panes).toHaveLength(2);
    const focused = panes.find((pane) => pane.dataset.chatId === focusedId)!;
    const other = panes.find((pane) => pane !== focused)!;
    expect(
      within(focused).getByRole("combobox", { name: "Message agent" }),
    ).toBeDisabled();
    const harnessTrigger = within(focused).getByRole("button", {
      name: "Harness and model",
    });
    fireEvent.click(harnessTrigger);
    const picker = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    expect(await within(picker).findByRole("alert")).toHaveTextContent(
      /can't start yet/,
    );
    expect(
      within(picker).getByRole("button", { name: "Continue in a new chat" }),
    ).toBeEnabled();
    expect(
      within(picker).getByRole("button", { name: "Open Settings" }),
    ).toBeEnabled();
    fireEvent.keyDown(picker, { key: "Escape" });
    expect(
      within(other).getByRole("combobox", { name: "Message agent" }),
    ).toBeEnabled();
    const home = screen.getByRole("button", { name: "Home" });
    home.focus();
    fireEvent.click(home);
    await settleLazyModules();
    expect(focused).toBeInTheDocument();
    expect(other).toBeInTheDocument();
    expect(
      useWorkbenchStore.getState().chatUiById[parentId]?.composerText,
    ).toBe("Parent draft");
    expect(useWorkbenchStore.getState().chatUiById[sideId]?.composerText).toBe(
      "Side draft",
    );
    expect(await ports.project.getBootstrapSnapshot()).toEqual(before);
    expect(create).not.toHaveBeenCalled();
  },
);

it.each([false, true])(
  "Home never saves more chats with navigation collapsed=%s",
  async (collapsed) => {
    const before = await ports.project.getBootstrapSnapshot();
    expect(before.project).not.toBeNull();
    expect(before.tabs.filter((tab) => tab.kind === "chat")).toHaveLength(1);
    expect(before.messages.length).toBeGreaterThan(0);
    const create = vi.spyOn(ports.chat, "createChat");
    render(<Workbench />);
    await settleLazyModules();
    if (collapsed) {
      fireEvent.click(
        screen.getByRole("button", { name: "Hide projects and chats" }),
      );
      await settleLazyModules();
    }
    const composer = screen.getByRole("combobox", { name: "Message agent" });
    fireEvent.change(composer, { target: { value: "Keep this unsent text" } });
    for (let click = 0; click < 3; click += 1) {
      const navigation = screen.getByRole("navigation", {
        name: "Sidebar sections",
      });
      await act(async () =>
        fireEvent.click(within(navigation).getAllByRole("button")[0]!),
      );
      await settleLazyModules();
    }
    const after = await ports.project.getBootstrapSnapshot();
    expect(
      after.tabs.filter((tab) => tab.kind === "chat").map((tab) => tab.title),
    ).toEqual(
      before.tabs.filter((tab) => tab.kind === "chat").map((tab) => tab.title),
    );
    expect(after.archivedChats).toEqual(before.archivedChats);
    expect(create).not.toHaveBeenCalled();
    expect(after.activeTabId).toBe(before.activeTabId);
    expect(after.messages).toEqual(before.messages);
    expect(after.project).toEqual(before.project);
    expect(
      screen.getByRole("radio", { name: "Agent", checked: true }),
    ).toBeVisible();
    expect(screen.queryByText(/New chat [234]/)).toBeNull();
    expect(screen.getByRole("button", { name: "Home" })).toBeVisible();
    expect(composer).toBeInTheDocument();
    expect(composer).toHaveValue("Keep this unsent text");
    expect(useWorkbenchStore.getState().newChatDraft).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /^New chat$/ }));
    await settleLazyModules();
    const draft = screen.getByRole("combobox", { name: "Message agent" });
    expect(draft).toHaveFocus();
    expect(draft).toHaveValue("");
    expect(
      document.querySelector(".project-chat[aria-current='page']"),
    ).toBeNull();
    screen.getByRole("button", { name: "Home" }).focus();
    fireEvent.keyDown(window, { key: "l", ctrlKey: true });
    expect(draft).toHaveFocus();
    fireEvent.change(draft, { target: { value: "Unsaved home text" } });
    fireEvent.click(screen.getByRole("button", { name: "Home" }));
    fireEvent.click(screen.getByRole("button", { name: /^New chat$/ }));
    await settleLazyModules();
    expect(screen.getByRole("combobox", { name: "Message agent" })).toHaveValue(
      "Unsaved home text",
    );
    expect(await ports.project.getBootstrapSnapshot()).toEqual(before);
    fireEvent.click(screen.getByRole("radio", { name: "Editor" }));
    await settleLazyModules();
    fireEvent.click(screen.getByRole("radio", { name: "Agent" }));
    await settleLazyModules();
    expect(screen.getByRole("combobox", { name: "Message agent" })).toHaveValue(
      "Unsaved home text",
    );
    await act(async () =>
      useWorkbenchStore.getState().activateTab(before.activeTabId!),
    );
    await settleLazyModules();
    expect(screen.getByRole("combobox", { name: "Message agent" })).toHaveValue(
      "Keep this unsent text",
    );
    fireEvent.click(screen.getByRole("button", { name: /^New chat$/ }));
    await settleLazyModules();
    expect(screen.getByRole("combobox", { name: "Message agent" })).toHaveValue(
      "Unsaved home text",
    );
  },
);

it.each([false, true])(
  "Home remains navigation with no workspace; collapsed=%s",
  async (collapsed) => {
    useWorkbenchStore.setState({
      project: null,
      projects: [],
      tabs: [],
      activeTabId: null,
    });
    const create = vi.spyOn(ports.chat, "createChat");
    const ensureLocal = vi.spyOn(ports.project, "ensureLocalProject");
    render(
      collapsed ? (
        <AgentCollapsedNavigation inert={false} onExpand={() => undefined} />
      ) : (
        <LeftSidebar />
      ),
    );
    for (let click = 0; click < 3; click += 1)
      fireEvent.click(screen.getByRole("button", { name: "Home" }));
    await settleLazyModules();
    expect(create).not.toHaveBeenCalled();
    expect(ensureLocal).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState().project).toBeNull();
    expect(useWorkbenchStore.getState().tabs).toEqual([]);
  },
);

it("uses the draft continuity path after project creation without creating a durable default chat", async () => {
  render(<Workbench />);
  await settleLazyModules();
  await act(async () => {
    expect(
      await useWorkbenchStore
        .getState()
        .createProject({ name: "Fresh project", sourceTokens: [] }),
    ).toBe(true);
  });
  await settleLazyModules();
  expect(
    await screen.findByRole("heading", { name: "What should we work on?" }),
  ).toBeVisible();
  const state = useWorkbenchStore.getState();
  expect(state.newChatDraft?.targetProjectId).toBe(state.project!.id);
  expect(state.tabs.filter((tab) => tab.kind === "chat")).toEqual([]);
  const project = screen
    .getByRole("button", { name: "Project Fresh project" })
    .closest(".project-entry")!;
  expect(project.querySelectorAll(".project-chat-row")).toHaveLength(0);
  expect((await ports.project.getBootstrapSnapshot()).tabs).toEqual([]);
});

it("opens the project-less new-chat draft on a fresh profile, so its harness pill switches the draft", async () => {
  Object.assign(browserSnapshot, {
    project: null,
    projects: [],
    unscopedChats: [],
    tabs: [],
    archivedChats: [],
    activeTabId: null,
    selectedRootId: null,
    selectedResource: null,
    messages: [],
    sessionId: null,
  });
  durableChatIds.clear();
  await useWorkbenchStore.getState().initialize();
  expect(useWorkbenchStore.getState().project).toBeNull();
  render(<AgentCenterKeeper windowMode="agent" />);
  await settleLazyModules();
  await vi.waitFor(() =>
    expect(useWorkbenchStore.getState().agentCenter).toBe("draft"),
  );
  const state = useWorkbenchStore.getState();
  expect(state.newChatDraft?.targetProjectId).toBeNull();
  expect(state.project?.name).toBe("Local");
  expect(durableChatIds.size).toBe(0);
});

it("sends Home's draft on the folderless local project with the harness chosen after opening, from a private folder", async () => {
  Object.assign(browserSnapshot, {
    project: null,
    projects: [],
    unscopedChats: [],
    tabs: [],
    archivedChats: [],
    activeTabId: null,
    selectedRootId: null,
    selectedResource: null,
    messages: [],
    sessionId: null,
  });
  durableChatIds.clear();
  await useWorkbenchStore.getState().initialize();
  await act(async () => useWorkbenchStore.getState().ensureLocalProject());
  const local = useWorkbenchStore.getState().project!;
  expect(local.roots).toEqual([]);
  const fixture = (id: string, name: string) => ({
    id,
    name,
    description: "",
    source: "builtIn" as const,
    transport: "acp" as const,
    installState: "available" as const,
    bindingId: `${id}-binding`,
    accountModelDiscovery: false,
  });
  useWorkbenchStore.setState({
    harnesses: [fixture("first", "First"), fixture("chosen", "Chosen")],
    selectedHarnessId: "first",
  });
  // Home on the local project, which has no folder for a session to run in.
  render(<AgentCenterKeeper windowMode="agent" />);
  await vi.waitFor(() =>
    expect(useWorkbenchStore.getState().agentCenter).toBe("draft"),
  );
  expect(useWorkbenchStore.getState().newChatDraft).toMatchObject({
    targetProjectId: local.id,
    harnessId: "first",
  });
  await act(async () => {
    const state = useWorkbenchStore.getState();
    await state.selectDraftHarness("chosen");
    state.updateNewChatDraft({ text: "Use the chosen harness" });
    await state.sendNewChatDraft();
  });
  const sent = useWorkbenchStore.getState();
  expect(sent.error).toBeNull();
  expect(sent.newChatDraft).toBeNull();
  expect(sent.project?.isInternal).toBe(true);
  expect(sent.project?.roots).toHaveLength(1);
  expect(sent.chatUiById[sent.activeTabId!]?.harnessId).toBe("chosen");
});
