import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { useWorkbenchStore } from "../app/store";
import { resetChatReadMarks } from "../features/chat/acp/chatReadMarks";
import {
  clearChatSearchFolderRequest,
  hasChatSearchFolderRequest,
  requestChatSearchInFolder,
} from "../features/chatSearch/chatSearchScope";
import { useAgentSettingsState } from "../features/settings/agentSettingsState";
import { NewChatDraftSurface } from "../features/chat/NewChatDraftSurface";
import { LeftSidebar } from "./LeftSidebar";
import { MAX_AGENT_RAIL_PROJECT_PREVIEW_CHATS } from "./agentChatRail";
import { resetAgentRailInteractions } from "./agentRailInteractions";
import { useAgentPanelView } from "./agentPanelView";
import {
  resetAgentRailViewPrefs,
  setAgentRailOrganize,
} from "./agentRailViewPrefs";

it("leaves the brand and the window mode switch to the title bar", () => {
  render(<LeftSidebar />);
  expect(screen.queryByRole("banner")).toBeNull();
  expect(screen.queryByRole("radiogroup", { name: "Window mode" })).toBeNull();
});

it("provides a separate icon rail and sidebar header with reachable chat actions", async () => {
  const createChat = vi.fn(async () => ({ status: "not-created" as const }));
  useWorkbenchStore.setState({
    project: { id: "sage", name: "Sage", roots: [] },
    createChat,
    harnesses: [
      {
        id: "available",
        name: "Available",
        description: "",
        source: "builtIn",
        transport: "acp",
        bindingId: "available-binding",
        accountModelDiscovery: false,
        installState: "available",
      },
    ],
    selectedHarnessId: "available",
  });
  render(<LeftSidebar />);
  expect(
    screen.getByRole("navigation", { name: "Sidebar sections" }),
  ).toBeInTheDocument();
  expect(
    screen
      .getByRole("complementary", { name: "Projects and chats" })
      .querySelector(".project-sidebar__brand"),
  ).toBeNull();
  fireEvent.click(
    within(
      screen.getByRole("navigation", { name: "Sidebar sections" }),
    ).getByRole("button", { name: "Home" }),
  );
  render(<NewChatDraftSurface />);
  expect(
    await screen.findByRole("heading", { name: "What should we work on?" }),
  ).toBeVisible();
  fireEvent.click(screen.getByRole("button", { name: "New chat" }));
  expect(screen.getByRole("combobox", { name: "Message agent" })).toHaveValue(
    "",
  );
  expect(useWorkbenchStore.getState().tabs).toEqual([]);
  expect(screen.queryByRole("searchbox", { name: "Search tasks" })).toBeNull();
  expect(screen.getByRole("button", { name: "Search chats" })).toBeEnabled();
  expect(
    screen.queryByRole("button", { name: "Open settings from rail" }),
  ).toBeNull();
});

it("dismisses the live palette without hiding persistent Agent navigation", async () => {
  useWorkbenchStore.setState({
    project: { id: "sage", name: "Sage", roots: [] },
  });
  render(<LeftSidebar />);

  fireEvent.click(screen.getByRole("button", { name: "Search chats" }));
  const search = await screen.findByRole("combobox", { name: "Search chats" });
  fireEvent.change(search, { target: { value: "example" } });
  fireEvent.keyDown(search, { key: "Escape" });

  expect(screen.queryByRole("searchbox", { name: "Search tasks" })).toBeNull();
  expect(
    screen.getByRole("complementary", { name: "Projects and chats" }),
  ).toBeVisible();
  expect(
    screen.queryByRole("button", { name: "Open projects and chats" }),
  ).toBeNull();
  await vi.waitFor(() =>
    expect(screen.getByRole("button", { name: "Search chats" })).toHaveFocus(),
  );

  fireEvent.click(screen.getByRole("button", { name: "Search chats" }));
  expect(screen.getByRole("combobox", { name: "Search chats" })).toHaveValue(
    "",
  );
});

it("keeps open and running chats keyboard-reachable in the sidebar", async () => {
  const activateTab = vi.fn(async () => undefined);
  useWorkbenchStore.setState({
    project: { id: "sage", name: "Sage", roots: [] },
    projects: [{ id: "sage", name: "Sage", rootCount: 1, lastOpenedAt: 1 }],
    tabs: [
      {
        id: "chat:open",
        kind: "chat",
        title: "Open task",
        position: 0,
        pinned: false,
        dirty: false,
        status: "idle",
      },
      {
        id: "chat:run",
        kind: "chat",
        title: "Running task",
        position: 1,
        pinned: false,
        dirty: false,
        status: "working",
      },
    ],
    activeTabId: "chat:open",
    activateTab,
    loadRepositoryInventory: vi.fn(async () => undefined),
  });
  render(<LeftSidebar />);
  const running = await screen.findByRole("button", {
    name: "Open chat Running task",
  });
  expect(running).toBeEnabled();
  running.focus();
  expect(running).toHaveFocus();
  fireEvent.click(running);
  expect(activateTab).toHaveBeenCalledWith("chat:run");
  expect(
    screen.getByRole("button", { name: "Open chat Open task" }),
  ).toBeEnabled();
});

it("opens Agent settings from the rail footer without opening an Editor tab", () => {
  const openSettings = vi.fn();
  useWorkbenchStore.setState({ openSettings });
  render(<LeftSidebar />);
  fireEvent.click(screen.getByRole("button", { name: "Open settings" }));
  expect(openSettings).not.toHaveBeenCalled();
  expect(useAgentSettingsState.getState().page).toBe("Appearance");
});

const initialState = useWorkbenchStore.getState();

it.each([false, true])(
  "scrolls a newly selected Chat beyond eight rows into view (collapsed: %s) without jumping on status updates",
  async (collapsed) => {
    const prior = Element.prototype.scrollIntoView;
    const seen: string[] = [];
    Element.prototype.scrollIntoView = function () {
      seen.push((this as HTMLElement).dataset.chatId ?? "");
    };
    const chats = Array.from({ length: 12 }, (_, position) => ({
      id: `chat-${position}`,
      kind: "chat" as const,
      title: `Chat ${position}`,
      position,
      pinned: false,
      dirty: false,
      status: "idle" as const,
    }));
    useWorkbenchStore.setState({
      project: { id: "sage", name: "Sage", roots: [] },
      projects: [{ id: "sage", name: "Sage", rootCount: 0, lastOpenedAt: 1 }],
      tabs: chats,
      activeTabId: "chat-0",
      projectTransitioning: false,
      loadRepositoryInventory: vi.fn(async () => undefined),
    });
    try {
      render(<LeftSidebar />);
      await waitFor(() => expect(seen).toEqual(["chat-0"]));
      if (collapsed)
        fireEvent.click(screen.getByRole("button", { name: "Project Sage" }));
      act(() => useWorkbenchStore.setState({ activeTabId: "chat-11" }));
      await waitFor(() => expect(seen).toEqual(["chat-0", "chat-11"]));
      expect(
        within(screen.getByRole("region", { name: "Projects" })).getAllByRole(
          "button",
          { name: /^Open chat / },
        ),
      ).toHaveLength(MAX_AGENT_RAIL_PROJECT_PREVIEW_CHATS);
      act(() =>
        useWorkbenchStore.setState({
          tabs: chats.map((chat) => ({ ...chat, updatedAt: 10 })),
        }),
      );
      expect(seen).toEqual(["chat-0", "chat-11"]);
    } finally {
      if (prior) Element.prototype.scrollIntoView = prior;
      else Reflect.deleteProperty(Element.prototype, "scrollIntoView");
    }
  },
);

afterEach(() => {
  cleanup();
  resetAgentRailInteractions();
  useAgentSettingsState.getState().close();
  clearChatSearchFolderRequest();
  resetChatReadMarks();
  resetAgentRailViewPrefs();
  useAgentPanelView.setState({ view: "home" });
  vi.restoreAllMocks();
  useWorkbenchStore.setState(initialState, true);
});

it("announces the New chat shortcut without printing it in the row", () => {
  render(<LeftSidebar />);
  const button = screen.getByRole("button", { name: "New chat" });
  expect(button).toHaveTextContent(/^New chat$/);
  expect(button).toHaveAttribute("aria-keyshortcuts", "Control+N");
});

it("keeps New chat available when no folder project is open", async () => {
  const ensureLocalProject = async () => {
    useWorkbenchStore.setState({
      project: { id: "local", name: "Local", roots: [] },
      tabs: [],
      activeTabId: null,
    });
  };
  useWorkbenchStore.setState({
    project: null,
    projects: [],
    ensureLocalProject,
  });
  render(<LeftSidebar />);
  const button = screen.getByRole("button", { name: "New chat" });
  expect(button).toBeEnabled();
  expect(
    screen.getByText(
      "Create a project to group chats and work with your files.",
    ),
  ).toBeInTheDocument();
  fireEvent.click(button);
  await waitFor(() => {
    expect(useWorkbenchStore.getState().newChatDraft).toMatchObject({
      projectId: "local",
      targetProjectId: null,
      submission: { status: "released" },
    });
  });
  expect(useWorkbenchStore.getState().tabs).toEqual([]);
});

it("lists chats under every project folder and opens a foreign chat", () => {
  const switchProject = vi.fn(async () => undefined);
  const openRailChat = vi.fn(async () => undefined);
  useWorkbenchStore.setState({
    project: { id: "sage", name: "Sage", roots: [] },
    projects: [
      {
        id: "cross",
        name: "Cross",
        rootCount: 1,
        lastOpenedAt: 2,
        railChats: [
          {
            id: "chat:cross",
            title: "Research agent memory",
            pinned: false,
            position: 0,
          },
        ],
      },
      { id: "sage", name: "Sage", rootCount: 1, lastOpenedAt: 1 },
    ],
    tabs: [
      {
        id: "chat:sage",
        kind: "chat",
        title: "Continue prior chat goal",
        position: 0,
        pinned: false,
        dirty: false,
        status: "idle",
      },
    ],
    activeTabId: "chat:sage",
    switchProject,
    openRailChat,
    loadRepositoryInventory: vi.fn(async () => undefined),
  });
  render(<LeftSidebar />);
  expect(
    screen.getByRole("button", {
      name: /^Open chat Continue prior chat goal(?:,|$)/,
    }),
  ).toBeInTheDocument();
  expect(
    screen.getByRole("button", {
      name: /^Open chat Research agent memory(?:,|$)/,
    }),
  ).toBeInTheDocument();
  fireEvent.click(
    screen.getByRole("button", {
      name: /^Open chat Research agent memory(?:,|$)/,
    }),
  );
  expect(openRailChat).toHaveBeenCalledWith("cross", "chat:cross");
  expect(switchProject).not.toHaveBeenCalled();
});

it("restores a foreign-folder archived chat without switching first", async () => {
  const restoreChat = vi.fn(async () => true);
  const switchProject = vi.fn(async () => undefined);
  useWorkbenchStore.setState({
    project: { id: "sage", name: "Sage", roots: [] },
    projects: [
      {
        id: "cross",
        name: "Cross",
        rootCount: 1,
        lastOpenedAt: 2,
        railChats: [],
        railArchived: [{ id: "chat:old", title: "Research" }],
      },
      { id: "sage", name: "Sage", rootCount: 1, lastOpenedAt: 1 },
    ],
    tabs: [
      {
        id: "chat:sage",
        kind: "chat",
        title: "Continue prior chat goal",
        position: 0,
        pinned: false,
        dirty: false,
        status: "idle",
      },
    ],
    activeTabId: "chat:sage",
    archivedChats: [],
    restoreChat,
    switchProject,
    loadRepositoryInventory: vi.fn(async () => undefined),
  });
  render(<LeftSidebar />);
  fireEvent.click(
    await screen.findByRole("button", { name: /^Archived chats:/ }),
  );
  fireEvent.click(
    screen.getByRole("button", { name: "Restore chat Research" }),
  );
  expect(restoreChat).toHaveBeenCalledWith("chat:old", "cross", "row");
  expect(switchProject).not.toHaveBeenCalled();
});

it("opens an unsent draft from a foreign project menu", async () => {
  useWorkbenchStore.setState({
    project: { id: "sage", name: "Sage", roots: [] },
    projects: [
      {
        id: "cross",
        name: "Cross",
        rootCount: 1,
        lastOpenedAt: 2,
        railChats: [
          {
            id: "chat:cross",
            title: "Research agent memory",
            pinned: false,
            position: 0,
          },
        ],
      },
      { id: "sage", name: "Sage", rootCount: 1, lastOpenedAt: 1 },
    ],
    tabs: [
      {
        id: "chat:sage",
        kind: "chat",
        title: "Continue prior chat goal",
        position: 0,
        pinned: false,
        dirty: false,
        status: "idle",
      },
    ],
    activeTabId: "chat:sage",
    loadRepositoryInventory: vi.fn(async () => undefined),
  });
  await useWorkbenchStore.getState().openNewChatDraft(null);
  useWorkbenchStore.getState().updateNewChatDraft({ text: "Keep my prompt" });
  render(<LeftSidebar />);
  fireEvent.click(
    await screen.findByRole("button", { name: "Project actions for Cross" }),
  );
  fireEvent.click(
    screen.getByRole("menuitem", { name: "New chat in project" }),
  );
  await waitFor(() => {
    expect(useWorkbenchStore.getState().newChatDraft).toMatchObject({
      projectId: "sage",
      targetProjectId: "cross",
      text: "Keep my prompt",
    });
  });
  expect(
    screen.queryByRole("button", { name: "Open chat Created foreign chat" }),
  ).toBeNull();
  expect(useWorkbenchStore.getState().project?.id).toBe("sage");
  expect(useWorkbenchStore.getState().activeTabId).toBe("chat:sage");
});

it("opens Chat search on a truncated foreign folder without switching", async () => {
  const switchProject = vi.fn(async () => undefined);
  useWorkbenchStore.setState({
    project: { id: "sage", name: "Sage", roots: [] },
    projects: [
      {
        id: "cross",
        name: "Cross",
        rootCount: 1,
        lastOpenedAt: 2,
        railChats: [
          {
            id: "chat:cross",
            title: "Research agent memory",
            pinned: false,
            position: 0,
          },
        ],
        railChatsTruncated: true,
      },
      { id: "sage", name: "Sage", rootCount: 1, lastOpenedAt: 1 },
    ],
    tabs: [
      {
        id: "chat:sage",
        kind: "chat",
        title: "Continue prior chat goal",
        position: 0,
        pinned: false,
        dirty: false,
        status: "idle",
      },
    ],
    activeTabId: "chat:sage",
    switchProject,
    loadRepositoryInventory: vi.fn(async () => undefined),
  });
  render(<LeftSidebar />);
  fireEvent.click(screen.getByRole("button", { name: "Show more" }));
  expect(switchProject).not.toHaveBeenCalled();
  expect(
    await screen.findByRole("combobox", { name: "Search chats" }),
  ).toHaveFocus();
  expect(screen.getByRole("tab", { name: /^All$/ })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  expect(useWorkbenchStore.getState().project?.id).toBe("sage");
});

it("continues In one list into Chat search when a folder holds more chats than the rail", async () => {
  useWorkbenchStore.setState({
    project: { id: "sage", name: "Sage", roots: [] },
    projects: [
      {
        id: "cross",
        name: "Cross",
        rootCount: 1,
        lastOpenedAt: 2,
        railChats: [
          {
            id: "chat:cross",
            title: "Research agent memory",
            pinned: false,
            position: 0,
            updatedAt: 5,
          },
        ],
        railChatsTruncated: true,
      },
      { id: "sage", name: "Sage", rootCount: 1, lastOpenedAt: 1 },
    ],
    tabs: [],
    activeTabId: null,
    loadRepositoryInventory: vi.fn(async () => undefined),
  });
  act(() => setAgentRailOrganize("list"));
  render(<LeftSidebar />);
  const recents = screen.getByRole("region", { name: "Recents" });
  fireEvent.click(
    await within(recents).findByRole("button", { name: "Show more" }),
  );
  expect(
    await screen.findByRole("combobox", { name: "Search chats" }),
  ).toHaveFocus();
  expect(screen.getByRole("tab", { name: /^All$/ })).toHaveAttribute(
    "aria-selected",
    "true",
  );
});

it("mounts the lazy Chat search dialog only for a folder request, including one made before the rail", async () => {
  useWorkbenchStore.setState({
    project: { id: "sage", name: "Sage", roots: [] },
    projects: [{ id: "sage", name: "Sage", rootCount: 1, lastOpenedAt: 1 }],
    loadRepositoryInventory: vi.fn(async () => undefined),
  });
  const { unmount } = render(<LeftSidebar />);
  await Promise.resolve();
  expect(screen.queryByRole("dialog", { name: "Search chats" })).toBeNull();
  unmount();

  requestChatSearchInFolder("sage");
  render(<LeftSidebar />);
  const dialog = await screen.findByRole("dialog", { name: "Search chats" });
  expect(
    within(dialog).getByRole("combobox", { name: "Search chats" }),
  ).toHaveFocus();
  expect(hasChatSearchFolderRequest()).toBe(false);
  fireEvent.keyDown(dialog, { key: "Escape" });
  expect(screen.queryByRole("dialog", { name: "Search chats" })).toBeNull();
  act(() => requestChatSearchInFolder("sage"));
  expect(screen.getByRole("dialog", { name: "Search chats" })).toBeTruthy();
});

it("organizes the sidebar by project or in one list, in either sort order", async () => {
  useWorkbenchStore.setState({
    project: { id: "sage", name: "Sage", roots: [] },
    projects: [
      {
        id: "cross",
        name: "Cross",
        rootCount: 1,
        lastOpenedAt: 2,
        railChats: [
          {
            id: "chat:cross",
            title: "Cross newest",
            pinned: false,
            position: 0,
            updatedAt: 300,
          },
        ],
      },
      { id: "sage", name: "Sage", rootCount: 1, lastOpenedAt: 1 },
    ],
    tabs: [
      {
        id: "chat:first",
        kind: "chat",
        title: "Sage first",
        position: 0,
        pinned: false,
        dirty: false,
        updatedAt: 100,
      },
      {
        id: "chat:second",
        kind: "chat",
        title: "Sage second",
        position: 1,
        pinned: false,
        dirty: false,
        updatedAt: 200,
      },
    ],
    activeTabId: "chat:first",
    loadRepositoryInventory: vi.fn(async () => undefined),
  });
  render(<LeftSidebar />);
  const titles = (region: HTMLElement) =>
    within(region)
      .getAllByRole("button", { name: /^Open chat / })
      .map((button) => button.textContent);
  const choose = async (submenu: string, choice: string) => {
    fireEvent.click(screen.getByRole("button", { name: "Sidebar options" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: submenu }));
    fireEvent.click(await screen.findByRole("menuitemradio", { name: choice }));
  };

  const sage = () =>
    screen
      .getByRole("button", { name: "Project Sage" })
      .closest(".project-entry") as HTMLElement;
  expect(titles(sage())).toEqual(["Sage second", "Sage first"]);

  await choose("Sort chats by", "Manual order");
  expect(titles(sage())).toEqual(["Sage first", "Sage second"]);

  await choose("Organize sidebar", "In one list");
  expect(screen.queryByRole("region", { name: "Projects" })).toBeNull();
  expect(titles(screen.getByRole("region", { name: "Recents" }))).toEqual([
    "Cross newest",
    "Sage first",
    "Sage second",
  ]);

  await choose("Sort chats by", "Last updated");
  expect(titles(screen.getByRole("region", { name: "Recents" }))).toEqual([
    "Cross newest",
    "Sage second",
    "Sage first",
  ]);
});

it("promotes pinned tasks without duplicating them in recents", async () => {
  const now = Date.now();
  useWorkbenchStore.setState({
    project: { id: "sage", name: "Sage", roots: [] },
    projects: [
      {
        id: "cross",
        name: "Cross",
        rootCount: 1,
        lastOpenedAt: 2,
        railChats: [
          {
            id: "chat:cross-pinned",
            title: "Pinned research",
            pinned: true,
            position: 0,
            updatedAt: now - 60_000,
          },
          {
            id: "chat:cross-recent",
            title: "Recent research",
            pinned: false,
            position: 1,
            updatedAt: now - 7_200_000,
          },
        ],
      },
      { id: "sage", name: "Sage", rootCount: 1, lastOpenedAt: 1 },
    ],
    tabs: [
      {
        id: "chat:sage",
        kind: "chat",
        title: "Build rail",
        position: 0,
        pinned: false,
        dirty: false,
        status: "idle",
        updatedAt: now - 86_400_000,
      },
    ],
    activeTabId: "chat:sage",
    loadRepositoryInventory: vi.fn(async () => undefined),
  });

  const state = useWorkbenchStore.getState();
  const [pinnedChat, privateChat] = state.projects[0].railChats!;
  useWorkbenchStore.setState({
    projects: [
      { ...state.projects[0], railChats: [pinnedChat] },
      state.projects[1],
    ],
    unscopedChats: [
      {
        id: "private",
        name: "",
        rootCount: 1,
        lastOpenedAt: now,
        railChats: [privateChat],
      },
    ],
  });
  render(<LeftSidebar />);

  const pinned = screen.getByRole("region", { name: "Pinned" });
  const projects = screen.getByRole("region", { name: "Projects" });
  const recent = screen.getByRole("region", { name: "Chats" });
  expect(
    pinned.compareDocumentPosition(recent) & Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
  expect(
    recent.compareDocumentPosition(projects) & Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
  expect(within(pinned).getByText("Pinned research")).toBeInTheDocument();
  expect(within(projects).queryByText("Pinned research")).toBeNull();
  expect(
    await within(recent).findByText("Recent research"),
  ).toBeInTheDocument();
  expect(
    within(recent).getByRole("button", {
      name: "Open chat Recent research",
    }),
  ).toBeEnabled();
  expect(within(recent).queryByText("Pinned research")).toBeNull();
  expect(screen.queryByRole("searchbox", { name: "Search tasks" })).toBeNull();
  expect(within(projects).queryByText("Recent research")).toBeNull();
});

it("keeps archive enabled for a project with other attached chats", async () => {
  useWorkbenchStore.setState({
    project: { id: "sage", name: "Sage", roots: [] },
    projects: [{ id: "sage", name: "Sage", rootCount: 1, lastOpenedAt: 1 }],
    tabs: Array.from({ length: 5 }, (_, index) => ({
      id: `chat:${index}`,
      kind: "chat" as const,
      title: index === 4 ? "Stale task" : `Other ${index}`,
      position: index,
      pinned: false,
      dirty: false,
      status: "idle" as const,
    })),
    activeTabId: "chat:0",
    loadRepositoryInventory: vi.fn(async () => undefined),
  });
  render(<LeftSidebar />);

  fireEvent.click(
    screen.getByRole("button", { name: "Chat actions for Stale task" }),
  );
  expect(
    await screen.findByRole("menuitem", { name: "Archive chat" }),
  ).toBeEnabled();
});

it("collapses Pinned and Projects but keeps Recents open", async () => {
  useWorkbenchStore.setState({
    project: { id: "sage", name: "Sage", roots: [] },
    projects: [{ id: "sage", name: "Sage", rootCount: 1, lastOpenedAt: 1 }],
    tabs: [
      {
        id: "chat:pinned",
        kind: "chat",
        title: "Pinned task",
        position: 0,
        pinned: true,
        dirty: false,
        status: "idle",
      },
      {
        id: "chat:recent",
        kind: "chat",
        title: "Recent task",
        position: 1,
        pinned: false,
        dirty: false,
        status: "idle",
        updatedAt: Date.now() - 60_000,
      },
    ],
    activeTabId: "chat:recent",
    loadRepositoryInventory: vi.fn(async () => undefined),
  });
  useWorkbenchStore.setState({
    unscopedChats: [
      {
        id: "private",
        name: "",
        rootCount: 1,
        lastOpenedAt: 1,
        railChats: [
          {
            id: "chat:private",
            title: "Unscoped task",
            pinned: false,
            position: 0,
            updatedAt: Date.now(),
          },
        ],
      },
    ],
  });
  render(<LeftSidebar />);

  for (const label of ["Pinned", "Projects"]) {
    const disclosure = within(
      screen.getByRole("region", { name: label }),
    ).getByRole("button", { name: label });
    expect(disclosure).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(disclosure);
    expect(disclosure).toHaveAttribute("aria-expanded", "false");
  }
  expect(
    within(screen.getByRole("region", { name: "Chats" })).getByRole("heading", {
      name: "Chats",
    }),
  ).toBeVisible();
  expect(screen.queryByRole("button", { name: "Chats" })).toBeNull();
});

it("groups attached chats with no listed project under Unknown project", () => {
  useWorkbenchStore.setState({
    project: { id: "missing", name: "Detached", roots: [] },
    projects: [],
    tabs: [
      {
        id: "chat:orphan",
        kind: "chat",
        title: "Unbound task",
        position: 0,
        pinned: false,
        dirty: false,
        status: "idle",
      },
    ],
    activeTabId: "chat:orphan",
    loadRepositoryInventory: vi.fn(async () => undefined),
  });
  render(<LeftSidebar />);

  const projects = screen.getByRole("region", { name: "Projects" });
  expect(within(projects).getByText("Unknown project")).toBeInTheDocument();
  expect(within(projects).getByText("Unbound task")).toBeInTheDocument();
});

it("shows a labelled running spinner and keeps fake account fields out of the sidebar", () => {
  useWorkbenchStore.setState({
    project: { id: "sage", name: "Sage", roots: [] },
    projects: [{ id: "sage", name: "Sage", rootCount: 1, lastOpenedAt: 1 }],
    tabs: [
      {
        id: "chat:run",
        kind: "chat",
        title: "Implement rail",
        position: 0,
        pinned: false,
        dirty: false,
        status: "working",
      },
    ],
    activeTabId: "chat:run",
    loadRepositoryInventory: vi.fn(async () => undefined),
  });
  render(<LeftSidebar />);

  const row = screen
    .getByRole("button", { name: /^Open chat Implement rail(?:,|$)/ })
    .closest(".project-chat-row");
  expect(
    within(row as HTMLElement).getByRole("img", { name: "Working" }),
  ).toBeInTheDocument();
  expect(document.querySelector(".project-sidebar__account")).toBeNull();
  expect(screen.queryByText(/@/)).toBeNull();
  expect(screen.getByRole("button", { name: "Open settings" })).toBeVisible();
});

it("disambiguates colliding sidebar names with paths and removes suffixes for unique names", () => {
  useWorkbenchStore.setState({
    projects: [
      {
        id: "one",
        name: "Sage",
        parentPath: "repos/first",
        rootCount: 1,
        lastOpenedAt: 1,
      },
      {
        id: "two",
        name: "Sage",
        parentPath: "repos/second",
        rootCount: 1,
        lastOpenedAt: 1,
      },
      {
        id: "three",
        name: "Unique",
        parentPath: "repos/third",
        rootCount: 1,
        lastOpenedAt: 1,
      },
    ],
    loadRepositoryInventory: async () => undefined,
  });
  render(<LeftSidebar />);
  expect(
    screen.getByRole("button", { name: "Project Sage, repos/first" }),
  ).toHaveTextContent("Sagerepos/first");
  expect(
    screen.getByRole("button", { name: "Project Sage, repos/second" }),
  ).toHaveTextContent("Sagerepos/second");
  expect(
    screen.getByRole("button", { name: "Project Unique" }),
  ).toHaveTextContent(/^Unique$/);
  act(() =>
    useWorkbenchStore.setState({
      projects: useWorkbenchStore
        .getState()
        .projects.filter((project) => project.id !== "two"),
    }),
  );
  expect(
    screen.getByRole("button", { name: "Project Sage" }),
  ).toHaveTextContent(/^Sage$/);
});

it("switches the panel list from the rail, lists harnesses in the panel and opens Archived chats in Settings", async () => {
  useWorkbenchStore.setState({
    project: { id: "sage", name: "Sage", roots: [] },
    projects: [{ id: "sage", name: "Sage", rootCount: 1, lastOpenedAt: 1 }],
    tabs: [
      {
        id: "chat:a",
        kind: "chat",
        title: "Live task",
        position: 0,
        pinned: false,
        dirty: false,
        status: "idle",
      },
    ],
    harnesses: [
      {
        id: "claude",
        name: "Claude Code",
        description: "",
        source: "builtIn",
        transport: "acp",
        bindingId: "claude-binding",
        accountModelDiscovery: false,
        installState: "available",
      },
      {
        id: "gemini",
        name: "Gemini CLI",
        description: "",
        source: "builtIn",
        transport: "acp",
        bindingId: null,
        accountModelDiscovery: false,
        installState: "unavailable",
        unavailableReason: "adapterAbsent",
      },
      {
        id: "omp",
        name: "Oh My Pi",
        description: "",
        source: "registry",
        transport: "acp",
        bindingId: null,
        accountModelDiscovery: false,
        installState: "notInstalled",
      },
    ],
    loadRepositoryInventory: vi.fn(async () => undefined),
  });
  render(<LeftSidebar />);
  const rail = screen.getByRole("navigation", { name: "Sidebar sections" });
  const railButton = (name: string) =>
    within(rail).getByRole("button", { name });
  expect(railButton("Home")).toHaveAttribute("aria-pressed", "true");
  expect(screen.getByRole("button", { name: "New chat" })).toBeVisible();

  fireEvent.click(railButton("Recent chats"));
  expect(railButton("Recent chats")).toHaveAttribute("aria-pressed", "true");
  expect(railButton("Home")).toHaveAttribute("aria-pressed", "false");
  const recent = screen.getByRole("region", { name: "Recent chats" });
  expect(
    await within(recent).findByRole("button", { name: "Open chat Live task" }),
  ).toBeVisible();
  expect(screen.queryByRole("button", { name: "New chat" })).toBeNull();

  fireEvent.click(railButton("Projects"));
  expect(screen.getByRole("region", { name: "Projects" })).toBeVisible();
  expect(screen.queryByRole("region", { name: "Recent chats" })).toBeNull();

  fireEvent.click(railButton("Archived chats"));
  expect(useAgentSettingsState.getState().page).toBe("Archived chats");
  expect(railButton("Archived chats")).not.toHaveAttribute("aria-pressed");
  act(() => useAgentSettingsState.getState().close());
  fireEvent.click(railButton("Harnesses"));
  expect(railButton("Harnesses")).toHaveAttribute("aria-pressed", "true");
  expect(useAgentSettingsState.getState().page).toBeNull();
  const panel = screen.getByRole("region", { name: "Harnesses" });
  const installed = await within(panel).findByRole("group", {
    name: "Installed",
  });
  expect(
    within(installed)
      .getAllByRole("button")
      .map((row) => row.getAttribute("aria-label")),
  ).toEqual(["Claude Code — available", "Gemini CLI — unavailable"]);
  const missing = within(panel).getByRole("group", { name: "Not installed" });
  expect(missing).toHaveTextContent("Oh My Pi");
  expect(within(installed).queryByText("Oh My Pi")).toBeNull();
  expect(
    within(panel).getByRole("button", { name: "Refresh harnesses" }),
  ).toBeEnabled();
  // A harness that cannot start opens its Settings page; so does Install.
  fireEvent.click(
    within(installed).getByRole("button", { name: "Gemini CLI — unavailable" }),
  );
  expect(useAgentSettingsState.getState().page).toBe("Harnesses");
  act(() => useAgentSettingsState.getState().close());
  fireEvent.click(
    within(missing).getByRole("button", { name: "Install Oh My Pi" }),
  );
  expect(useAgentSettingsState.getState().page).toBe("Harnesses");
  act(() => useAgentSettingsState.getState().close());
  fireEvent.click(
    within(panel).getByRole("button", { name: "Harness settings" }),
  );
  expect(useAgentSettingsState.getState().page).toBe("Harnesses");

  fireEvent.click(railButton("Home"));
  expect(screen.getByRole("button", { name: "New chat" })).toBeVisible();
});
