import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { useWorkbenchStore } from "../app/store";
import { settleLazyModules } from "../test/settleLazyModules";
import { Workbench } from "./Workbench";
import { useAgentSettingsState } from "../features/settings/agentSettingsState";
import { clearChatSearchFolderRequest } from "../features/chatSearch/chatSearchScope";

vi.mock("../features/chat/ChatSurface", () => ({
  ChatSurface: () => <textarea aria-label="Composer" />,
}));

const initialState = useWorkbenchStore.getState();
const tabs = ["a", "b"].map((name, position) => ({
  id: `chat:${name}`,
  kind: "chat" as const,
  title: `Chat ${name}`,
  position,
  pinned: false,
  dirty: false,
}));
let resizeCenter: (width: number) => void;

beforeEach(() => {
  resizeCenter = () => undefined;
  localStorage.clear();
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
      constructor(private callback: ResizeObserverCallback) {}
      observe(target: Element) {
        if (target.id === "agent-chat-panel")
          resizeCenter = (width) =>
            act(() =>
              this.callback(
                [{ contentRect: { width } } as ResizeObserverEntry],
                {} as ResizeObserver,
              ),
            );
      }
      unobserve() {}
      disconnect() {}
    },
  );
  useWorkbenchStore.setState({
    ...initialState,
    phase: "ready",
    project: { id: "project-a", name: "A", roots: [] },
    projects: [{ id: "project-a", name: "A", rootCount: 0, lastOpenedAt: 1 }],
    tabs,
    activeTabId: "chat:b",
    sidebarOpen: true,
    activateTab: vi.fn(async (activeTabId) =>
      useWorkbenchStore.setState({ activeTabId, agentCenter: "chat" }),
    ),
    createChat: vi.fn(async () => {
      useWorkbenchStore.setState({
        tabs: [...tabs, { ...tabs[0]!, id: "chat:new", title: "New chat" }],
        activeTabId: "chat:new",
      });
      return { status: "confirmed" as const, chatId: "chat:new" };
    }),
  });
});

afterEach(() => {
  cleanup();
  useAgentSettingsState.getState().close();
  clearChatSearchFolderRequest();
  localStorage.clear();
  vi.unstubAllGlobals();
  useWorkbenchStore.setState(initialState, true);
});

it("toggles Agent navigation with Ctrl+B without creating a Chat", async () => {
  const { container } = render(<Workbench />);
  await settleLazyModules();
  fireEvent.keyDown(window, { key: "b", ctrlKey: true });
  await settleLazyModules();
  expect(container.querySelector(".workbench")).toHaveClass(
    "workbench--navigation-collapsed",
  );
  fireEvent.keyDown(window, { key: "b", ctrlKey: true });
  await settleLazyModules();
  expect(container.querySelector(".workbench")).not.toHaveClass(
    "workbench--navigation-collapsed",
  );
  expect(useWorkbenchStore.getState().createChat).not.toHaveBeenCalled();
});

it("auto-hides under 800px, returns as an overlay, and restores the docked panel when widened", async () => {
  const resizeWindow = (width: number) =>
    act(() => {
      vi.stubGlobal("innerWidth", width);
      window.dispatchEvent(new Event("resize"));
    });
  const { container } = render(<Workbench />);
  await settleLazyModules();
  const workbench = container.querySelector(".workbench");
  const body = () => container.querySelector(".workbench__body");
  expect(workbench).not.toHaveClass("workbench--navigation-collapsed");
  resizeWindow(799);
  await settleLazyModules();
  expect(workbench).toHaveClass("workbench--navigation-collapsed");
  expect(body()).not.toHaveClass("workbench__body--navigation-overlay");
  fireEvent.click(
    screen.getByRole("button", { name: "Show projects and chats" }),
  );
  await settleLazyModules();
  expect(body()).toHaveClass("workbench__body--navigation-overlay");
  expect(
    screen.getByRole("complementary", { name: "Projects and chats" }),
  ).toBeInTheDocument();
  // The overlay floats over the chat; the grid keeps only the icon rail.
  expect((body() as HTMLElement).style.gridTemplateColumns).toBe(
    "48px minmax(0, 1fr)",
  );
  // A press outside the panel, or Escape, puts it away; inside it stays.
  fireEvent.pointerDown(
    screen.getByRole("complementary", { name: "Projects and chats" }),
  );
  expect(body()).toHaveClass("workbench__body--navigation-overlay");
  fireEvent.pointerDown(container.querySelector(".center-region")!);
  await settleLazyModules();
  expect(body()).not.toHaveClass("workbench__body--navigation-overlay");
  fireEvent.click(
    screen.getByRole("button", { name: "Show projects and chats" }),
  );
  await settleLazyModules();
  expect(body()).toHaveClass("workbench__body--navigation-overlay");
  fireEvent.keyDown(document, { key: "Escape" });
  await settleLazyModules();
  expect(body()).not.toHaveClass("workbench__body--navigation-overlay");
  fireEvent.click(
    screen.getByRole("button", { name: "Show projects and chats" }),
  );
  await settleLazyModules();
  resizeWindow(800);
  await settleLazyModules();
  expect(workbench).not.toHaveClass("workbench--navigation-collapsed");
  expect(body()).not.toHaveClass("workbench__body--navigation-overlay");
  // A collapse chosen above 800px is kept through the auto-hidden band.
  fireEvent.keyDown(window, { key: "b", ctrlKey: true });
  await settleLazyModules();
  expect(workbench).toHaveClass("workbench--navigation-collapsed");
  resizeWindow(640);
  resizeWindow(1200);
  await settleLazyModules();
  expect(workbench).toHaveClass("workbench--navigation-collapsed");
});

it.each(["button", "shortcut"])(
  "opens visible Chat search from Agent Settings using the %s",
  async (trigger) => {
    render(<Workbench />);
    await settleLazyModules();
    if (trigger === "button") {
      fireEvent.click(
        screen.getByRole("button", { name: "Hide projects and chats" }),
      );
    }
    act(() => useAgentSettingsState.getState().open());
    expect(
      await screen.findByRole("dialog", { name: "Settings" }),
    ).toBeVisible();
    expect(screen.queryByRole("textbox", { name: "Composer" })).toBeNull();
    if (trigger === "button")
      fireEvent.click(screen.getByRole("button", { name: "Search chats" }));
    else fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    expect(
      await screen.findByRole("dialog", { name: "Search chats" }),
    ).toBeVisible();
    expect(useAgentSettingsState.getState().page).toBeNull();
    expect(screen.queryByRole("dialog", { name: "Settings" })).toBeNull();
  },
);

it("starts a fresh profile in Agent, and never adds a chat when resources collapse or the center crosses 860px", async () => {
  const { container } = render(<Workbench />);
  await settleLazyModules();
  expect(
    screen.getByRole("radio", { name: "Agent", checked: true }),
  ).toBeInTheDocument();
  const visibleChats = () =>
    [...container.querySelectorAll(".agent-chat-pane")].map((pane) =>
      pane.getAttribute("data-chat-id"),
    );
  for (const width of [859, 860, 1200]) {
    resizeCenter(width);
    expect(visibleChats()).toEqual(["chat:b"]);
  }
  fireEvent.click(screen.getByRole("button", { name: /Show files & preview/ }));
  resizeCenter(700);
  expect(
    screen.queryByRole("button", {
      name: "Collapse files, changes, and preview",
    }),
  ).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Hide files & preview" }));
  resizeCenter(1200);
  expect(visibleChats()).toEqual(["chat:b"]);
  fireEvent.click(screen.getByRole("button", { name: "New chat" }));
  await settleLazyModules();
  expect(visibleChats()).toEqual([]);
  expect(
    screen.getByRole("heading", { name: "What should we work on?" }),
  ).toBeVisible();
  expect(useWorkbenchStore.getState().tabs).toEqual(tabs);
});

it("opens an empty Overview from a new chat's toolbar row", async () => {
  const { container } = render(<Workbench />);
  await settleLazyModules();
  fireEvent.click(screen.getByRole("button", { name: "New chat" }));
  await settleLazyModules();
  const toolbar = container.querySelector(".title-bar") as HTMLElement;
  expect(within(toolbar).getByText("New chat")).toBeVisible();
  fireEvent.click(within(toolbar).getByRole("button", { name: "Overview" }));
  const overview = await screen.findByRole("dialog", { name: "Overview" });
  // Nothing to review before the chat exists; only workspace session info shows.
  expect(
    within(overview).getByRole("region", { name: "Session" }),
  ).toHaveTextContent("A");
  expect(
    within(overview).queryByRole("region", { name: "Changes" }),
  ).toBeNull();
  expect(
    within(overview).queryByRole("region", { name: "Outputs" }),
  ).toBeNull();
});

it("keeps the right-pane toggle in the toolbar for a new chat and opens the launcher", async () => {
  const { container } = render(<Workbench />);
  await settleLazyModules();
  fireEvent.click(screen.getByRole("button", { name: "New chat" }));
  await settleLazyModules();
  expect(
    screen.getByRole("heading", { name: "What should we work on?" }),
  ).toBeVisible();
  const toolbar = container.querySelector(".title-bar") as HTMLElement;
  const toggle = within(toolbar).getByRole("button", {
    name: /Show files & preview/,
  });
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  expect(toggle).toHaveClass("pill-button");
  fireEvent.click(toggle);
  await settleLazyModules();
  const pane = screen.getByRole("complementary", { name: "Files & preview" });
  const launcher = within(pane).getByRole("region", { name: "New tab" });
  // A draft has no chat to review yet; a new page is a click away.
  expect(
    await within(launcher).findByRole("button", { name: "Changes" }),
  ).toBeDisabled();
  expect(
    within(launcher).getByRole("button", { name: "Browser tab" }),
  ).toBeInTheDocument();
  const hide = within(toolbar).getByRole("button", {
    name: "Hide files & preview",
  });
  expect(hide).toHaveAttribute("aria-expanded", "true");
  fireEvent.click(hide);
  expect(
    within(toolbar).getByRole("button", { name: /Show files & preview/ }),
  ).toHaveAttribute("aria-expanded", "false");
});

it("opens a chat's pane with Changes and Browser one click away", async () => {
  const { container } = render(<Workbench />);
  await settleLazyModules();
  const toolbar = container.querySelector(".title-bar") as HTMLElement;
  fireEvent.click(
    within(toolbar).getByRole("button", { name: /Show files & preview/ }),
  );
  await settleLazyModules();
  const pane = screen.getByRole("complementary", { name: "Files & preview" });
  const launcher = within(pane).getByRole("region", { name: "New tab" });
  expect(
    await within(launcher).findByRole("button", { name: "Changes" }),
  ).toBeEnabled();
  expect(
    within(launcher).getByRole("button", { name: "Browser tab" }),
  ).toBeInTheDocument();
});

it("collapses navigation to its icon rail, keeps header New chat usable, and restores the user's divider width", async () => {
  const { container } = render(<Workbench />);
  await settleLazyModules();
  const splitter = screen.getByRole("separator", {
    name: "Resize project and chat rail",
  });
  fireEvent.keyDown(splitter, { key: "End" });
  const body = container.querySelector(".workbench__body") as HTMLElement;
  const columns = body.style.gridTemplateColumns;
  expect(columns).toMatch(/^504px /);
  fireEvent.click(
    screen.getByRole("button", { name: "Hide projects and chats" }),
  );
  expect(
    screen.getByRole("button", { name: "Show projects and chats" }),
  ).toHaveAttribute("aria-expanded", "false");
  await settleLazyModules();
  expect(
    container.querySelector(".project-sidebar__icon-rail"),
  ).toBeInTheDocument();
  expect(container.querySelector(".workbench")).toHaveClass(
    "workbench--navigation-collapsed",
  );
  expect(container.querySelector(".project-sidebar__scroll")).toBeNull();
  expect(container.querySelector(".project-sidebar__actions")).toBeNull();
  expect(container.querySelector(".project-sidebar__account")).toBeNull();
  expect(body.style.gridTemplateColumns).toBe("48px minmax(0, 1fr)");
  expect(
    screen.queryByRole("separator", { name: "Resize project and chat rail" }),
  ).toBeNull();
  const newChat = container.querySelector<HTMLButtonElement>(
    ".agent-task-header button[aria-label='New chat']",
  )!;
  fireEvent.click(newChat);
  await settleLazyModules();
  expect(
    screen.getByRole("heading", { name: "What should we work on?" }),
  ).toBeVisible();
  expect(useWorkbenchStore.getState().tabs).toEqual(tabs);
  fireEvent.click(
    screen.getByRole("button", { name: "Show projects and chats" }),
  );
  expect(body.style.gridTemplateColumns).toBe(columns);
  expect(
    container.querySelector(".agent-task-header button[aria-label='New chat']"),
  ).toBeNull();
});

it("keeps the right pane hidden on startup, new chats, and empty chat switches, while staying open for chats with resources", async () => {
  localStorage.setItem(
    "sage.workbench.layout.v1",
    JSON.stringify({
      editorToolRailWidth: 272,
      windowMode: "agent",
      agentPaneOpen: true,
      agentPaneMaximized: true,
    }),
  );
  const { container } = render(<Workbench />);
  await settleLazyModules();
  const toolbar = container.querySelector(".title-bar") as HTMLElement;
  // Even if an earlier layout persisted agentPaneOpen, an empty chat starts collapsed.
  expect(
    within(toolbar).getByRole("button", { name: /Show files & preview/ }),
  ).toHaveAttribute("aria-expanded", "false");
  expect(
    screen.queryByRole("separator", { name: "Resize files & preview" }),
  ).toBeNull();

  // Explicit user open expands the pane and exposes only the title-bar Hide toggle.
  fireEvent.click(
    within(toolbar).getByRole("button", { name: /Show files & preview/ }),
  );
  await settleLazyModules();
  expect(
    within(toolbar).getByRole("button", { name: "Hide files & preview" }),
  ).toHaveAttribute("aria-expanded", "true");
  expect(
    screen.queryByRole("button", {
      name: "Collapse files, changes, and preview",
    }),
  ).toBeNull();

  // Clicking New chat collapses an inline expanded right pane too.
  fireEvent.click(screen.getByRole("button", { name: "New chat" }));
  await settleLazyModules();
  expect(
    within(toolbar).getByRole("button", { name: /Show files & preview/ }),
  ).toHaveAttribute("aria-expanded", "false");

  // Re-open on chat:b, then switch to chat:a (no resources) -> auto-collapses.
  fireEvent.click(screen.getByRole("button", { name: /Open chat Chat b/ }));
  await settleLazyModules();
  fireEvent.click(
    within(toolbar).getByRole("button", { name: /Show files & preview/ }),
  );
  await settleLazyModules();
  expect(
    within(toolbar).getByRole("button", { name: "Hide files & preview" }),
  ).toHaveAttribute("aria-expanded", "true");
  fireEvent.click(screen.getByRole("button", { name: /Open chat Chat a/ }));
  await settleLazyModules();
  expect(
    within(toolbar).getByRole("button", { name: /Show files & preview/ }),
  ).toHaveAttribute("aria-expanded", "false");

  // Switching to a chat that already owns an open browser tab keeps the pane open.
  act(() => {
    useWorkbenchStore.setState((state) => ({
      tabs: [
        ...state.tabs,
        {
          id: "browser:b",
          kind: "browser",
          title: "Docs",
          position: state.tabs.length,
          pinned: false,
          dirty: false,
          browserUrl: "https://example.com",
          ownerChatId: "chat:b",
        },
      ],
    }));
  });
  fireEvent.click(
    within(toolbar).getByRole("button", { name: /Show files & preview/ }),
  );
  await settleLazyModules();
  fireEvent.click(screen.getByRole("button", { name: /Open chat Chat b/ }));
  await settleLazyModules();
  expect(
    within(toolbar).getByRole("button", { name: "Hide files & preview" }),
  ).toHaveAttribute("aria-expanded", "true");
});
