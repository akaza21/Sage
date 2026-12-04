import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { useState } from "react";

import { useWorkbenchStore } from "../app/store";
import {
  seedSnapshotOwner,
  snapshotRef,
  snapshotResource,
} from "../app/agentDiff.fixture";
import { clearAcpProjectionRegistry } from "../app/acpProjectionRegistry";
import {
  openAgentArtifact,
  openAgentFolderInEditor,
} from "../app/openAgentArtifact";
import { openAgentInEditor } from "../app/openAgentInEditor";
import { getWorkbenchPorts } from "../ports/workbenchRuntime";
import { useQuickOpenStore } from "../features/quickOpen/quickOpenState";
import { resetEditorHistory } from "../app/editorHistory";
import { useTerminalDockStore } from "../app/terminalDockStore";
import { clearChatSearchFolderRequest } from "../features/chatSearch/chatSearchScope";
import { LeftSidebar } from "./LeftSidebar";
import { TitleBar } from "./TitleBar";
import { preloadSearchablePicker } from "../ui/searchablePickerLoad";
import { useSideChatState } from "./sideChatState";
import { resetAgentChatHistory } from "./agentChatHistory";

beforeAll(() => preloadSearchablePicker());

const initialState = useWorkbenchStore.getState();

it("keeps brand artwork and the wordmark out of the title bar", () => {
  const { container } = render(
    <TitleBar mode="agent" onModeChange={vi.fn()} />,
  );
  expect(
    container.querySelector(".title-bar__mark, .title-bar__brand"),
  ).toBeNull();
  expect(screen.queryByText("Sage")).toBeNull();
});

afterEach(() => {
  cleanup();
  resetAgentChatHistory();
  resetEditorHistory();
  useTerminalDockStore.setState({ visible: false, ready: false, error: null });
  clearChatSearchFolderRequest();
  clearAcpProjectionRegistry();
  vi.restoreAllMocks();
  useWorkbenchStore.setState(initialState, true);
});

function seedChats() {
  useWorkbenchStore.setState({
    phase: "ready",
    projectGeneration: 3,
    nativeTransitionEpoch: 2,
    projectTransitioning: false,
    projects: [
      { id: "project-a", name: "Workspace", rootCount: 1, lastOpenedAt: 1 },
    ],
    project: { id: "project-a", name: "Workspace", roots: [] },
    tabs: [
      {
        id: "chat:b",
        kind: "chat",
        title: "Chat: Review",
        position: 0,
        pinned: false,
        dirty: false,
      },
      {
        id: "file:app",
        kind: "file",
        title: "app.ts",
        position: 1,
        pinned: false,
        dirty: false,
        resource: { rootId: "root-a", relativePath: "src/app.ts" },
      },
    ],
    activeTabId: "chat:b",
    sidebarOpen: false,
    sidebarView: "explorer",
  });
}

describe("TitleBar center chrome", () => {
  it("keeps the mode chooser and Agent chat search named and keyboard reachable", () => {
    seedChats();
    const onModeChange = vi.fn();
    render(<TitleBar mode="editor" onModeChange={onModeChange} />);

    const modes = screen.getByRole("radiogroup", { name: "Window mode" });
    const agent = within(modes).getByRole("radio", { name: "Agent" });
    const editor = within(modes).getByRole("radio", { name: "Editor" });
    expect(editor).toBeChecked();
    expect(agent).not.toBeChecked();

    editor.focus();
    fireEvent.keyDown(editor, { key: "ArrowRight" });
    fireEvent.click(agent);
    expect(onModeChange).toHaveBeenCalledWith("agent");
  });

  it("keeps the mode chooser anchored at the toolbar's end in both Agent and Editor", () => {
    seedChats();
    const { rerender } = render(
      <TitleBar mode="agent" onModeChange={vi.fn()} />,
    );
    const slot = (name: string) =>
      document.querySelector(`.title-bar__${name}`);

    for (const mode of ["agent", "editor", "agent"] as const) {
      rerender(<TitleBar mode={mode} onModeChange={vi.fn()} />);
      const modes = screen.getByRole("radiogroup", { name: "Window mode" });
      expect(slot("end")).toContainElement(modes);
      expect(screen.queryByText("Sage")).toBeNull();
    }

    rerender(
      <TitleBar mode="agent" agentNavigationCollapsed onModeChange={vi.fn()} />,
    );
    expect(
      within(screen.getByRole("banner")).getByRole("button", {
        name: "Search chats",
      }),
    ).toBeEnabled();
    rerender(
      <TitleBar
        mode="agent"
        agentNavigationCollapsed={false}
        onModeChange={vi.fn()}
      />,
    );
    expect(
      within(screen.getByRole("banner")).queryByRole("button", {
        name: "Search chats",
      }),
    ).toBeNull();
  });

  it("shows Back and Forward in Agent, Command Center and navigation in Editor, and no chat title", async () => {
    seedChats();
    const { rerender } = render(
      <TitleBar mode="agent" onModeChange={vi.fn()} />,
    );
    const banner = screen.getByRole("banner");
    expect(within(banner).queryByText("Review")).toBeNull();
    expect(screen.getByRole("button", { name: "Back" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Forward" })).toBeDisabled();
    expect(screen.queryByRole("button", { name: "Search files" })).toBeNull();

    rerender(<TitleBar mode="editor" onModeChange={vi.fn()} />);
    expect(await screen.findByRole("button", { name: "Back" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Forward" })).toBeDisabled();
    const searchFiles = screen.getByRole("button", { name: "Search files" });
    expect(searchFiles).toHaveTextContent("Workspace");
    expect(
      screen.getByRole("button", { name: "Toggle Left Sidebar" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Toggle Bottom Panel" }),
    ).toBeInTheDocument();
    fireEvent.click(searchFiles);
    expect(useQuickOpenStore.getState().open).toBe(true);
    useQuickOpenStore.setState({ open: false });
    expect(
      within(screen.getByRole("banner")).queryByRole("button", {
        name: "Search chats",
      }),
    ).toBeNull();
  });

  it("offers Back once another chat is shown, and a side chat counts as its parent", () => {
    seedChats();
    const { tabs } = useWorkbenchStore.getState();
    useWorkbenchStore.setState({
      tabs: [
        ...tabs,
        {
          id: "side-1",
          kind: "chat",
          title: "Side chat",
          position: 2,
          pinned: false,
          dirty: false,
        },
        {
          id: "chat:c",
          kind: "chat",
          title: "Chat: Other",
          position: 3,
          pinned: false,
          dirty: false,
        },
      ],
    });
    useSideChatState.setState({
      sides: [{ id: "side-1", projectId: "project-a", parentChatId: "chat:b" }],
    });
    try {
      render(<TitleBar mode="agent" onModeChange={vi.fn()} />);
      const back = screen.getByRole("button", { name: "Back" });
      act(() => useWorkbenchStore.setState({ activeTabId: "side-1" }));
      expect(back).toBeDisabled();
      act(() => useWorkbenchStore.setState({ activeTabId: "chat:c" }));
      expect(back).toBeEnabled();
      expect(back).toHaveAttribute("data-tooltip", "Back (Alt+Left)");
    } finally {
      useSideChatState.setState({ sides: [] });
    }
  });

  it("opens Chat search from the search chord and shows it on the control when sidebar is collapsed", async () => {
    seedChats();
    render(
      <>
        <TitleBar
          mode="agent"
          agentNavigationCollapsed
          onModeChange={vi.fn()}
        />
        <LeftSidebar />
      </>,
    );
    const titleSearch = within(screen.getByRole("banner")).getByRole("button", {
      name: "Search chats",
    });
    expect(titleSearch).toHaveAttribute("data-tooltip", "");
    expect(titleSearch).toHaveAttribute("aria-keyshortcuts", "Control+K");
    expect(screen.queryByRole("dialog", { name: "Search chats" })).toBeNull();

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });

    expect(
      await screen.findByRole("dialog", { name: "Search chats" }),
    ).toBeTruthy();
  });

  it("omits a duplicate settings gear in Editor mode (owned by the activity rail)", () => {
    seedChats();
    render(<TitleBar mode="editor" onModeChange={vi.fn()} />);

    expect(screen.queryByRole("button", { name: "Open settings" })).toBeNull();
  });

  it("opens Chat search from Agent without switching to Search files", async () => {
    seedChats();
    render(
      <>
        <TitleBar
          mode="agent"
          agentNavigationCollapsed
          onModeChange={vi.fn()}
        />
        <LeftSidebar />
      </>,
    );
    const titleSearch = within(screen.getByRole("banner")).getByRole("button", {
      name: "Search chats",
    });
    expect(titleSearch).toBeEnabled();
    fireEvent.click(titleSearch);
    const dialog = await screen.findByRole("dialog", { name: "Search chats" });
    expect(
      within(dialog).getByRole("combobox", { name: "Search chats" }),
    ).toHaveFocus();
    expect(useWorkbenchStore.getState().sidebarView).toBe("explorer");
    expect(useWorkbenchStore.getState().sidebarOpen).toBe(false);
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(titleSearch).toHaveFocus());
  });

  it("opens one Chat search from the titlebar when collapsed with persistent Agent navigation", async () => {
    seedChats();
    render(
      <>
        <TitleBar
          mode="agent"
          agentNavigationCollapsed
          onModeChange={vi.fn()}
        />
        <LeftSidebar />
      </>,
    );
    const titleSearch = within(screen.getByRole("banner")).getByRole("button", {
      name: "Search chats",
    });
    expect(
      screen.getByRole("complementary", { name: "Projects and chats" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "Open projects and chats" }),
    ).toBeNull();
    expect(screen.getByRole("button", { name: "New chat" })).toBeVisible();
    titleSearch.focus();
    fireEvent.click(titleSearch);
    const dialog = await screen.findByRole("dialog", { name: "Search chats" });
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
    const query = within(dialog).getByRole("combobox", {
      name: "Search chats",
    });
    expect(query).toHaveFocus();
    fireEvent.click(within(dialog).getByRole("tab", { name: "Chats" }));
    expect(within(dialog).getByRole("tab", { name: "Chats" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(titleSearch).toHaveFocus());
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByRole("button", { name: "New chat" })).toBeVisible();
    expect(useWorkbenchStore.getState().sidebarOpen).toBe(false);
  });

  it("consumes a titlebar request queued before the lazy Agent body mounts", async () => {
    seedChats();
    const { rerender } = render(
      <TitleBar mode="agent" agentNavigationCollapsed onModeChange={vi.fn()} />,
    );
    const titleSearch = within(screen.getByRole("banner")).getByRole("button", {
      name: "Search chats",
    });
    titleSearch.focus();
    fireEvent.click(titleSearch);
    expect(screen.queryByRole("dialog")).toBeNull();
    rerender(
      <>
        <TitleBar
          mode="agent"
          agentNavigationCollapsed
          onModeChange={vi.fn()}
        />
        <LeftSidebar />
      </>,
    );
    const dialog = await screen.findByRole("dialog", { name: "Search chats" });
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() =>
      expect(
        within(screen.getByRole("banner")).getByRole("button", {
          name: "Search chats",
        }),
      ).toHaveFocus(),
    );
  });

  it("retains one search owner as persistent navigation resizes", async () => {
    seedChats();
    const view = (width: number) => (
      <div style={{ width }}>
        <TitleBar
          mode="agent"
          agentNavigationCollapsed
          onModeChange={vi.fn()}
        />
        <LeftSidebar />
      </div>
    );
    const { rerender } = render(view(480));
    fireEvent.click(
      within(screen.getByRole("banner")).getByRole("button", {
        name: "Search chats",
      }),
    );
    const dialog = await screen.findByRole("dialog", { name: "Search chats" });
    for (const width of [720, 1280, 480]) {
      rerender(view(width));
      expect(screen.getAllByRole("dialog", { name: "Search chats" })).toEqual([
        dialog,
      ]);
    }
  });
});

describe("TitleBar Editor mode routing and Agent return-to-chat", () => {
  it("opens diff or folder in Editor mode and restores the originating chat tab and scroll position on Agent click", async () => {
    seedSnapshotOwner();
    const state = useWorkbenchStore.getState();
    useWorkbenchStore.setState({
      phase: "ready",
      tabs: [
        ...state.tabs,
        {
          id: snapshotRef.chatId,
          kind: "chat",
          title: "Origin Chat",
          position: 0,
          pinned: false,
          dirty: false,
        },
        {
          id: "chat:other",
          kind: "chat",
          title: "Other Chat",
          position: 1,
          pinned: false,
          dirty: false,
        },
      ],
      activeTabId: snapshotRef.chatId,
    });
    vi.spyOn(getWorkbenchPorts().chat, "activateChat").mockImplementation(
      async (layout, epoch) => ({
        committed: true,
        transitionEpoch: epoch + 1,
        snapshot: {
          transitionEpoch: epoch + 1,
          phase: "ready",
          projects: [],
          project: useWorkbenchStore.getState().project,
          tabs: layout.tabs,
          archivedChats: [],
          activeTabId: layout.activeTabId,
          selectedRootId: layout.selectedRootId,
          selectedResource: layout.selectedResource,
          harnesses: [],
          sessionId: null,
          selectedHarnessId: null,
          selectedModelId: null,
          messages: [],
          repositories: { roots: [], truncated: false, elapsedMs: 0 },
          turnChanges: [],
          recoveredBuffers: [],
          recoveryNotice: null,
        } as never,
        recoveryError: null,
      }),
    );
    vi.spyOn(
      getWorkbenchPorts().repository,
      "resolveResourceRepository",
    ).mockResolvedValue({
      projectId: snapshotRef.projectId,
      transitionEpoch: 1,
      repository: { rootId: snapshotResource.rootId, relativePath: "" },
    });
    vi.spyOn(getWorkbenchPorts().repository, "getFileDiff").mockResolvedValue({
      resource: snapshotResource,
      binary: false,
      truncated: false,
      hunks: [],
    });

    const pane = document.createElement("div");
    pane.className = "agent-chat-pane";
    pane.dataset.chatId = snapshotRef.chatId;
    const list = document.createElement("div");
    list.className = "message-list";
    Object.defineProperty(list, "scrollHeight", {
      value: 1200,
      configurable: true,
    });
    Object.defineProperty(list, "clientHeight", {
      value: 400,
      configurable: true,
    });
    list.scrollTop = 240;
    const navEvents: string[] = [];
    list.addEventListener("sage-chat-navigation", () =>
      navEvents.push("paused"),
    );
    pane.append(list);
    document.body.append(pane);

    function Harness() {
      const [mode, setMode] = useState<"agent" | "editor">("agent");
      return (
        <>
          <TitleBar mode={mode} onModeChange={setMode} />
          <span data-testid="mode">{mode}</span>
        </>
      );
    }

    render(<Harness />);
    expect(screen.getByTestId("mode")).toHaveTextContent("agent");

    // openAgentArtifact peeks in Agent mode without switching to Editor.
    await act(async () => {
      await openAgentArtifact({
        owner: snapshotRef,
        target: "workingTreeDiff",
        resource: snapshotResource,
      });
    });
    expect(screen.getByTestId("mode")).toHaveTextContent("agent");

    // Explicit openAgentInEditor switches to Editor mode and captures return anchor.
    await act(async () => {
      await openAgentInEditor({
        kind: "artifact",
        owner: snapshotRef,
        target: "workingTreeDiff",
        resource: snapshotResource,
      });
    });
    expect(screen.getByTestId("mode")).toHaveTextContent("editor");

    // Simulate Chromium resetting hidden scroller position while Agent Activity sleeps.
    list.scrollTop = 0;

    fireEvent.click(screen.getByRole("radio", { name: "Agent" }));
    await waitFor(() =>
      expect(screen.getByTestId("mode")).toHaveTextContent("agent"),
    );
    await waitFor(() => {
      expect(useWorkbenchStore.getState().activeTabId).toBe(snapshotRef.chatId);
      expect(list.scrollTop).toBe(240);
      expect(navEvents.length).toBeGreaterThanOrEqual(1);
    });

    // Folder click also enters Editor Explorer with folder selected and returns cleanly.
    const folder = {
      rootId: snapshotResource.rootId,
      relativePath: "src/features",
    };
    act(() => {
      openAgentFolderInEditor(snapshotRef, folder);
    });
    await waitFor(() => {
      expect(screen.getByTestId("mode")).toHaveTextContent("editor");
      expect(useWorkbenchStore.getState().sidebarOpen).toBe(true);
      expect(useWorkbenchStore.getState().sidebarView).toBe("explorer");
      expect(useWorkbenchStore.getState().selectedResource).toEqual(folder);
    });
    pane.remove();
  });

  it("uses Local Scratch label in Command Center and toggles sidebar and bottom panel in Editor", async () => {
    useWorkbenchStore.setState({
      phase: "ready",
      project: {
        id: "scratch-1",
        isInternal: true,
        name: "9c8b4340-0000-4000-8000-000000000001",
        roots: [],
      },
      sidebarOpen: true,
    });
    useTerminalDockStore.setState({ ready: true, visible: false, error: null });

    render(<TitleBar mode="editor" onModeChange={vi.fn()} />);

    expect(
      await screen.findByRole("button", { name: "Search files" }),
    ).toHaveTextContent("Local Scratch");

    const toggleSidebarButton = await screen.findByRole("button", {
      name: "Toggle Left Sidebar",
    });
    expect(toggleSidebarButton).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(toggleSidebarButton);
    expect(useWorkbenchStore.getState().sidebarOpen).toBe(false);

    const togglePanelButton = await screen.findByRole("button", {
      name: "Toggle Bottom Panel",
    });
    await waitFor(() => expect(togglePanelButton).toBeEnabled());
    fireEvent.click(togglePanelButton);
    expect(useTerminalDockStore.getState().visible).toBe(true);

    fireEvent.keyDown(window, { key: "j", ctrlKey: true });
    expect(useTerminalDockStore.getState().visible).toBe(false);
  });
});
