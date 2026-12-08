import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { acpProjectionStoreFor } from "../../features/chat/acp/state/acpProjectionRegistry";
import {
  agentArtifactFollowRecordFor,
  useAgentArtifactFollowStore,
} from "../../shared/state/agentArtifactFollowStore";
import {
  clearAgentChatOwner,
  pinAgentChatOwner,
} from "../../shared/state/agentChatOwner";
import { usePinnedAppsStore } from "../../features/browser/state/pinnedAppsStore";
import { useWorkbenchStore } from "../../app/store";
import type { AgentArtifactOwner } from "../../domain/agentArtifact";
import type { WorkbenchTab } from "../../domain/chat";
import type {
  PinnedAppAccess,
  PinnedAppScope,
  PinnedAppView,
} from "../../ports/nativePinnedAppsPort";
import { useAgentChangesState } from "../../shared/state/agentChangesState";
import { AgentArtifactTabStrip } from "../artifacts/AgentArtifactTabStrip";
import { AgentIconRail } from "./AgentIconRail";
import { useAgentPaneViewsFor } from "../artifacts/useAgentArtifactFollowLifecycle";
import { AgentRailSections } from "./AgentRailSections";
import { resetAgentRailViewPrefs } from "./agentRailViewPrefs";
import { setBrowserTabDrag } from "../tabs/spacesDrag";
import { tab as makeTab } from "../../test/__tests__/factories";

function installFakeNativeIpc(initial: PinnedAppView[]) {
  let apps = [...initial];
  const calls: Array<{ cmd: string; args: Record<string, unknown> }> = [];
  const invoke = async (cmd: string, args: Record<string, unknown> = {}) => {
    calls.push({ cmd, args });
    if (cmd === "plugin:event|listen") return 1;
    if (cmd === "browser_pinned_apps_list") return [...apps];
    if (cmd === "browser_pinned_app_pin") {
      const input = args.input as {
        tabId?: string;
        url?: string;
        title?: string;
        scope?: PinnedAppScope;
        projectId?: string;
        agentAccess?: PinnedAppAccess;
        keepAlive?: boolean;
      };
      const url = input.url ?? "https://github.com";
      const created: PinnedAppView = {
        id: `app_${apps.length + 1}`,
        title: input.title ?? new URL(url).hostname,
        url,
        allowedOrigin: new URL(url).origin,
        iconKind: "monogram",
        iconValue: (input.title ?? new URL(url).hostname)
          .slice(0, 1)
          .toUpperCase(),
        scope: input.scope ?? "global",
        projectId: input.scope === "project" ? (input.projectId ?? null) : null,
        agentAccess: input.agentAccess ?? "readOnly",
        keepAlive: input.keepAlive ?? false,
        sortOrder: apps.length,
        lastActiveAt: Date.now(),
        createdAt: Date.now(),
        lifecycleState: input.tabId ? "active" : "cold",
        boundTabId: input.tabId ?? null,
        agentActive: false,
      };
      apps = [...apps, created];
      return created;
    }
    if (cmd === "browser_pinned_app_update") {
      const input = args.input as {
        appId: string;
        title?: string;
        scope?: PinnedAppScope;
        projectId?: string | null;
        agentAccess?: PinnedAppAccess;
        keepAlive?: boolean;
      };
      apps = apps.map((item) =>
        item.id === input.appId
          ? {
              ...item,
              title: input.title ?? item.title,
              scope: input.scope ?? item.scope,
              projectId:
                input.projectId !== undefined
                  ? input.projectId
                  : item.projectId,
              agentAccess: input.agentAccess ?? item.agentAccess,
              keepAlive: input.keepAlive ?? item.keepAlive,
            }
          : item,
      );
      return apps.find((item) => item.id === input.appId) ?? null;
    }
    if (cmd === "browser_pinned_app_open") {
      const app = apps.find((item) => item.id === args.appId)!;
      const tabId = app.boundTabId ?? "browser-11";
      const updated: PinnedAppView = {
        ...app,
        boundTabId: tabId,
        lifecycleState: "active",
      };
      apps = apps.map((item) => (item.id === app.id ? updated : item));
      return { app: updated, tabId, created: app.boundTabId === null };
    }
    if (cmd === "browser_pinned_app_unpin") {
      apps = apps.filter((item) => item.id !== args.appId);
      return null;
    }
    return null;
  };
  Object.assign(window, {
    __TAURI_INTERNALS__: {
      invoke,
      transformCallback: () => 1,
      unregisterCallback: () => undefined,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main" },
      },
    },
  });
  return { calls };
}

function makePinnedApp(overrides: Partial<PinnedAppView> = {}): PinnedAppView {
  return {
    id: "app_gmail",
    title: "Gmail",
    url: "https://mail.google.com/mail/u/0/#inbox",
    allowedOrigin: "https://mail.google.com",
    iconKind: "monogram",
    iconValue: "G",
    scope: "global",
    projectId: null,
    agentAccess: "readOnly",
    keepAlive: false,
    sortOrder: 0,
    lastActiveAt: 1,
    createdAt: 1,
    lifecycleState: "active",
    boundTabId: "browser-5",
    agentActive: false,
    ...overrides,
  };
}

function makeBrowserTab(overrides: Partial<WorkbenchTab> = {}): WorkbenchTab {
  return {
    id: "browser-5",
    kind: "browser",
    title: "GitHub",
    position: 0,
    pinned: false,
    dirty: false,
    browserUrl: "https://github.com/org/repo",
    ...overrides,
  };
}

afterEach(() => {
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  clearAgentChatOwner();
  resetAgentRailViewPrefs();
  setBrowserTabDrag(null);
  useAgentArtifactFollowStore.getState().clear();
  useAgentChangesState.getState().select(false);
  useWorkbenchStore.setState({
    project: null,
    tabs: [],
    activeTabId: null,
    userOpenedBrowserTabId: null,
    activeEditor: null,
  });
  usePinnedAppsStore.setState({
    apps: [],
    loadedProjectKey: null,
    loading: false,
    error: null,
  });
});

describe("Option C Far-Left Rail Spaces", () => {
  it("does not render an APPS section in the middle AgentRailSections sidebar", () => {
    render(
      <AgentRailSections
        pinned={[]}
        projects={[]}
        recent={[]}
        all={[]}
        allOverflowProjectId={null}
        currentProjectId="proj-1"
        currentChatId={null}
        prefs={{
          organize: "project",
          ordering: "recency",
          projectSort: "custom",
          chatFilter: "all",
          archivedOnly: false,
          showSubtitle: false,
          showTimestamps: true,
          showStatusBadges: true,
          autoPin: false,
        }}
        onCreateProject={vi.fn()}
        onShowMore={vi.fn()}
      />,
    );
    expect(screen.queryByRole("region", { name: "Apps" })).toBeNull();
    expect(
      screen.queryByText(/Pin any web app or drag a browser tab here/i),
    ).toBeNull();
  });

  it("renders top 3 pinned Spaces directly on the 48px icon rail with overflow badge, active indicator, and right-click menu", async () => {
    const seeded = [
      makePinnedApp({
        id: "app_1",
        title: "GitHub",
        url: "https://github.com",
        allowedOrigin: "https://github.com",
        boundTabId: "browser-1",
      }),
      makePinnedApp({
        id: "app_2",
        title: "Linear",
        url: "https://linear.app",
        allowedOrigin: "https://linear.app",
        boundTabId: null,
      }),
      makePinnedApp({
        id: "app_3",
        title: "Gmail",
        url: "https://mail.google.com",
        allowedOrigin: "https://mail.google.com",
        boundTabId: null,
      }),
      makePinnedApp({
        id: "app_4",
        title: "Notion",
        url: "https://www.notion.so",
        allowedOrigin: "https://www.notion.so",
        boundTabId: null,
      }),
    ];
    installFakeNativeIpc(seeded);
    useWorkbenchStore.setState({
      project: { id: "proj-1", name: "Sage", roots: [] } as never,
      tabs: [
        makeBrowserTab({
          id: "browser-1",
          title: "GitHub",
          browserUrl: "https://github.com",
        }),
      ],
      activeTabId: "browser-1",
    });

    render(<AgentIconRail />);

    const ghBtn = await screen.findByRole("button", {
      name: "GitHub · github.com",
    });
    expect(ghBtn).toHaveAttribute("aria-current", "page");
    expect(ghBtn).toHaveClass("sp-btn--active");
    expect(
      screen.getByRole("button", { name: "Linear · linear.app" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Gmail · mail.google.com" }),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Notion · www.notion.so" }),
    ).toBeNull();

    const spacesBtn = screen.getByRole("button", { name: "Spaces" });
    expect(spacesBtn).toHaveTextContent("+1");

    // Right-click top-3 icon opens quick menu with clear verb labels to toggle scope or unpin
    fireEvent.contextMenu(ghBtn);
    const menu = await screen.findByRole("menu", { name: "GitHub actions" });
    fireEvent.click(
      within(menu).getByRole("menuitem", { name: "Pin to this project only" }),
    );
    await waitFor(() => {
      expect(
        usePinnedAppsStore.getState().apps.find((a) => a.id === "app_1")?.scope,
      ).toBe("project");
    });

    fireEvent.contextMenu(ghBtn);
    const menuProject = await screen.findByRole("menu", {
      name: "GitHub actions",
    });
    fireEvent.click(
      within(menuProject).getByRole("menuitem", { name: "Move to Global" }),
    );
    await waitFor(() => {
      expect(
        usePinnedAppsStore.getState().apps.find((a) => a.id === "app_1")?.scope,
      ).toBe("global");
    });

    fireEvent.contextMenu(ghBtn);
    const menu2 = await screen.findByRole("menu", { name: "GitHub actions" });
    fireEvent.click(
      within(menu2).getByRole("menuitem", { name: "Unpin from Spaces" }),
    );
    await waitFor(() => {
      expect(
        screen.queryByRole("button", { name: "GitHub · github.com" }),
      ).toBeNull();
    });
  });

  it("opens the Spaces flyout, adds a URL, shows Global/Project badges, unpins, and closes on Escape", async () => {
    installFakeNativeIpc([]);
    useWorkbenchStore.setState({
      project: { id: "proj-1", name: "Sage", roots: [] } as never,
    });

    render(<AgentIconRail />);
    const spacesBtn = await screen.findByRole("button", { name: "Spaces" });
    fireEvent.click(spacesBtn);

    const dialog = await screen.findByRole("dialog", { name: "Spaces" });
    expect(
      within(dialog).getByText(
        "No pinned Spaces yet — hover, right-click, or drag any browser tab here.",
      ),
    ).toBeInTheDocument();

    fireEvent.click(within(dialog).getByRole("button", { name: "Add URL" }));
    expect(
      within(dialog).queryByRole("button", { name: "Add URL" }),
    ).toBeNull();
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(
      within(dialog).getByRole("button", { name: "Add URL" }),
    ).toBeVisible();
    fireEvent.click(within(dialog).getByRole("button", { name: "Add URL" }));
    fireEvent.change(within(dialog).getByLabelText("Space URL"), {
      target: { value: "docs.rs" },
    });
    fireEvent.change(within(dialog).getByLabelText("Space title"), {
      target: { value: "Docs.rs" },
    });
    fireEvent.change(within(dialog).getByLabelText("Space scope"), {
      target: { value: "project" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "Add" }));

    await waitFor(() => {
      expect(
        screen.getByRole("button", { name: "Docs.rs · docs.rs" }),
      ).toBeInTheDocument();
    });

    // Reopen flyout to verify Project badge, unpin, and Escape dismissal
    fireEvent.click(spacesBtn);
    const reopened = await screen.findByRole("dialog", { name: "Spaces" });
    expect(within(reopened).getByText("Project")).toBeInTheDocument();
    expect(within(reopened).getByText("docs.rs")).toBeInTheDocument();

    fireEvent.click(
      within(reopened).getByRole("button", {
        name: "Unpin Docs.rs from Spaces",
      }),
    );
    await waitFor(() => {
      expect(
        within(reopened).getByText(/No pinned Spaces yet/i),
      ).toBeInTheDocument();
    });

    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "Spaces" })).toBeNull();
  });

  it("opens a pinned Space from the rail without switching chat and expands a collapsed right pane", async () => {
    installFakeNativeIpc([makePinnedApp()]);
    const owner = {
      projectId: "proj-1",
      chatId: "chat-b",
      sessionId: "sess-b",
    } as AgentArtifactOwner;
    pinAgentChatOwner("chat-b");
    acpProjectionStoreFor("chat-b").setState({
      page: {
        projectId: "proj-1",
        chatId: "chat-b",
        currentSessionId: "sess-b",
      } as never,
    });
    useAgentChangesState.getState().show(owner, 1);
    useWorkbenchStore.setState({
      project: { id: "proj-1", name: "Sage", roots: [] } as never,
      tabs: [
        makeBrowserTab({
          id: "browser-5",
          title: "Sent Mail - Gmail",
          browserUrl: "https://mail.google.com/mail/u/0/#sent",
          ownerChatId: "chat-a",
        }),
        makeTab({ id: "file-1", title: "README.md", position: 1 }),
      ],
      activeTabId: "file-1",
    });

    const onExpandedChange = vi.fn();
    function CollapsedPaneObserver() {
      useAgentPaneViewsFor("chat-b", false, onExpandedChange);
      return null;
    }

    render(
      <>
        <CollapsedPaneObserver />
        <AgentIconRail />
      </>,
    );

    const gmailBtn = await screen.findByRole("button", {
      name: "Gmail · mail.google.com",
    });
    fireEvent.click(gmailBtn);

    await waitFor(() => {
      expect(useWorkbenchStore.getState().activeTabId).toBe("browser-5");
    });
    expect(onExpandedChange).toHaveBeenCalledWith(true);
    const followRecord = agentArtifactFollowRecordFor(
      useAgentArtifactFollowStore.getState().records,
      owner,
    );
    expect(followRecord?.selected).toEqual({ kind: "tab", tabId: "browser-5" });
  });
});

describe("Browser Tab Pinning Paths (Hover Pin, Right-Click Menu, Pointer Drag-to-Rail)", () => {
  function renderTabStripWithRail(tab: WorkbenchTab, closeTab = vi.fn()) {
    return render(
      <>
        <AgentIconRail />
        <AgentArtifactTabStrip
          artifacts={[tab]}
          selectedTarget={{ kind: "tab", tabId: tab.id }}
          focusedOwner={
            {
              projectId: "proj-1",
              chatId: "chat-1",
              sessionId: "sess-1",
            } as AgentArtifactOwner
          }
          focusedPage={null}
          previewSelected={false}
          previewOpen={false}
          subagentTabs={[]}
          selectedSubagentKey={null}
          subagentSelected={false}
          onSelectSubagentTab={vi.fn()}
          onCloseSubagentTab={vi.fn()}
          record={null}
          availableTargets={[{ kind: "tab", tabId: tab.id }]}
          activateTab={vi.fn()}
          closeTab={closeTab}
        />
      </>,
    );
  }

  it("Path 1: toggles pin via inline tab hover pin button directly to the left of Close", async () => {
    installFakeNativeIpc([]);
    const tab = makeBrowserTab();
    useWorkbenchStore.setState({
      project: { id: "proj-1", name: "Sage", roots: [] } as never,
      tabs: [tab],
      activeTabId: tab.id,
    });
    renderTabStripWithRail(tab);

    const pinBtn = await screen.findByRole("button", { name: "Pin to Spaces" });
    const closeBtn = screen.getByRole("button", { name: "Close GitHub" });
    expect(pinBtn.nextElementSibling).toBe(closeBtn);

    fireEvent.click(pinBtn);
    await waitFor(() => {
      expect(
        screen.getByRole("button", { name: "Unpin from Spaces" }),
      ).toHaveClass("tab__pin--pinned");
    });

    fireEvent.click(screen.getByRole("button", { name: "Unpin from Spaces" }));
    await waitFor(() => {
      expect(
        screen.getByRole("button", { name: "Pin to Spaces" }),
      ).not.toHaveClass("tab__pin--pinned");
    });
  });

  it("Path 2: pins globally, pins to project, unpins, and closes via browser tab right-click context menu", async () => {
    const { calls } = installFakeNativeIpc([]);
    const closeTab = vi.fn();
    const tab = makeBrowserTab();
    useWorkbenchStore.setState({
      project: { id: "proj-1", name: "Sage", roots: [] } as never,
      tabs: [tab],
      activeTabId: tab.id,
    });
    renderTabStripWithRail(tab, closeTab);

    await screen.findByRole("button", { name: "Pin to Spaces" });
    const tabButton = screen.getByRole("tab", { name: /Browser/ });
    fireEvent.contextMenu(tabButton.parentElement!);

    const menu = await screen.findByRole("menu", {
      name: "Tab actions for GitHub",
    });
    expect(
      within(menu).getByRole("menuitem", { name: "Pin to Spaces" }),
    ).toBeEnabled();
    fireEvent.click(
      within(menu).getByRole("menuitem", { name: "Pin to this project only" }),
    );

    await waitFor(() => {
      expect(
        calls.some(
          (call) =>
            call.cmd === "browser_pinned_app_pin" &&
            (call.args.input as { scope?: string; projectId?: string })
              .scope === "project" &&
            (call.args.input as { projectId?: string }).projectId === "proj-1",
        ),
      ).toBe(true);
    });

    // Right-click again now shows Unpin from Spaces and Close tab
    fireEvent.contextMenu(tabButton.parentElement!);
    const menu2 = await screen.findByRole("menu", {
      name: "Tab actions for GitHub",
    });
    expect(
      within(menu2).getByRole("menuitem", { name: "Unpin from Spaces" }),
    ).toBeInTheDocument();
    expect(
      within(menu2).queryByRole("menuitem", {
        name: "Pin to this project only",
      }),
    ).toBeNull();
    fireEvent.click(within(menu2).getByRole("menuitem", { name: "Close tab" }));
    expect(closeTab).toHaveBeenCalledWith(tab.id);
  });

  it("Path 4: pointer-drags a browser tab onto the far-left rail drop zone with pointer capture and pins it to Spaces", async () => {
    const { calls } = installFakeNativeIpc([]);
    const tab = makeBrowserTab({
      id: "browser-7",
      title: "Linear",
      browserUrl: "https://linear.app/team",
    });
    useWorkbenchStore.setState({
      project: { id: "proj-1", name: "Sage", roots: [] } as never,
      tabs: [tab],
      activeTabId: tab.id,
    });
    renderTabStripWithRail(tab);

    // Ensure lazy dock mounts so drag chip & drop hint render
    await screen.findByRole("button", { name: "Spaces" });

    const rail = document.querySelector<HTMLElement>(
      "[data-spaces-drop-zone]",
    )!;
    vi.spyOn(rail, "getBoundingClientRect").mockReturnValue({
      left: 0,
      top: 40,
      right: 48,
      bottom: 800,
      width: 48,
      height: 760,
      x: 0,
      y: 40,
      toJSON: () => ({}),
    });

    const tabWrapper = screen.getByRole("tab", { name: /Browser/ })
      .parentElement as HTMLElement;
    const setPointerCapture = vi.fn();
    const releasePointerCapture = vi.fn();
    tabWrapper.setPointerCapture = setPointerCapture;
    tabWrapper.releasePointerCapture = releasePointerCapture;

    fireEvent.pointerDown(tabWrapper, {
      button: 0,
      pointerId: 3,
      clientX: 400,
      clientY: 60,
    });
    // Cross 8px threshold -> enters drag mode and captures pointer
    fireEvent.pointerMove(window, {
      pointerId: 3,
      clientX: 360,
      clientY: 60,
    });
    expect(setPointerCapture).toHaveBeenCalledWith(3);
    expect(rail).toHaveAttribute("data-spaces-drop-active", "ready");
    expect(screen.getByText("Drop to pin to Spaces")).toBeInTheDocument();

    // Move over the extreme-left 48px rail
    fireEvent.pointerMove(window, {
      pointerId: 3,
      clientX: 24,
      clientY: 160,
    });
    expect(rail).toHaveAttribute("data-spaces-drop-active", "hover");

    // Drop inside the rail drop zone -> pins to Spaces
    fireEvent.pointerUp(window, {
      pointerId: 3,
      clientX: 24,
      clientY: 160,
    });
    expect(releasePointerCapture).toHaveBeenCalledWith(3);
    expect(rail).not.toHaveAttribute("data-spaces-drop-active");

    await waitFor(() => {
      expect(
        calls.some(
          (call) =>
            call.cmd === "browser_pinned_app_pin" &&
            (call.args.input as { tabId?: string; url?: string }).tabId ===
              "browser-7" &&
            (call.args.input as { url?: string }).url ===
              "https://linear.app/team",
        ),
      ).toBe(true);
    });
    expect(
      await screen.findByRole("button", { name: "Linear · linear.app" }),
    ).toBeInTheDocument();
  });
});

describe("usePinnedAppsStore project-switch race protection (FE-1)", () => {
  it("ignores stale refresh and reorder responses from an earlier project after switching A -> B", async () => {
    const appA = makePinnedApp({
      id: "app_a",
      title: "Alpha App",
      scope: "project",
      projectId: "proj-a",
    });
    const appB = makePinnedApp({
      id: "app_b",
      title: "Beta App",
      scope: "project",
      projectId: "proj-b",
    });

    const pendingList = new Map<string, (apps: PinnedAppView[]) => void>();
    let resolveReorderA!: (apps: PinnedAppView[]) => void;

    Object.assign(window, {
      __TAURI_INTERNALS__: {
        invoke: (cmd: string, args: Record<string, unknown> = {}) => {
          if (cmd === "plugin:event|listen") return Promise.resolve(1);
          if (cmd === "browser_pinned_apps_list") {
            const projectId = String(args.projectId ?? "__none__");
            return new Promise<PinnedAppView[]>((resolve) => {
              pendingList.set(projectId, resolve);
            });
          }
          if (cmd === "browser_pinned_app_reorder") {
            return new Promise<PinnedAppView[]>((resolve) => {
              resolveReorderA = resolve;
            });
          }
          return Promise.resolve(null);
        },
        transformCallback: () => 1,
        unregisterCallback: () => undefined,
        metadata: {
          currentWindow: { label: "main" },
          currentWebview: { label: "main" },
        },
      },
    });

    const store = usePinnedAppsStore.getState();
    const refreshA = store.refresh("proj-a");
    const reorderA = store.reorder(["app_a"], "proj-a");
    const refreshB = store.refresh("proj-b");

    await waitFor(() => {
      expect(pendingList.has("proj-a")).toBe(true);
      expect(pendingList.has("proj-b")).toBe(true);
      expect(resolveReorderA).toBeDefined();
    });

    // Project B resolves first.
    pendingList.get("proj-b")?.([appB]);
    await refreshB;
    expect(usePinnedAppsStore.getState().apps.map((a) => a.id)).toEqual([
      "app_b",
    ]);
    expect(usePinnedAppsStore.getState().loadedProjectKey).toBe("proj-b");

    // Stale refresh and reorder for Project A resolve afterwards — must NOT overwrite B!
    pendingList.get("proj-a")?.([appA]);
    resolveReorderA([appA]);
    await Promise.all([refreshA, reorderA]);

    expect(usePinnedAppsStore.getState().apps.map((a) => a.id)).toEqual([
      "app_b",
    ]);
    expect(usePinnedAppsStore.getState().loadedProjectKey).toBe("proj-b");
  });

  it("clears loading when reorder supersedes an in-flight refresh", async () => {
    const app1 = makePinnedApp({ id: "app_1", title: "One" });
    const app2 = makePinnedApp({ id: "app_2", title: "Two" });
    let resolveList!: (apps: PinnedAppView[]) => void;
    let resolveReorder!: (apps: PinnedAppView[]) => void;
    Object.defineProperty(window, "__TAURI_INTERNALS__", {
      configurable: true,
      writable: true,
      value: {
        invoke: vi.fn((cmd: string) => {
          if (cmd === "plugin:event|listen") return Promise.resolve(1);
          if (cmd === "browser_pinned_apps_list") {
            return new Promise<PinnedAppView[]>((resolve) => {
              resolveList = resolve;
            });
          }
          if (cmd === "browser_pinned_app_reorder") {
            return new Promise<PinnedAppView[]>((resolve) => {
              resolveReorder = resolve;
            });
          }
          return Promise.resolve([]);
        }),
        transformCallback: () => 1,
        unregisterCallback: () => undefined,
        metadata: {
          currentWindow: { label: "main" },
          currentWebview: { label: "main" },
        },
      },
    });

    const store = usePinnedAppsStore.getState();
    const pendingRefresh = store.refresh("proj-1");
    expect(usePinnedAppsStore.getState().loading).toBe(true);
    const pendingReorder = store.reorder(["app_2", "app_1"], "proj-1");

    await waitFor(() => {
      expect(resolveList).toBeDefined();
      expect(resolveReorder).toBeDefined();
    });

    resolveReorder([app2, app1]);
    await pendingReorder;
    expect(usePinnedAppsStore.getState().loading).toBe(false);
    expect(usePinnedAppsStore.getState().apps.map((a) => a.id)).toEqual([
      "app_2",
      "app_1",
    ]);

    resolveList([app1, app2]);
    await pendingRefresh;
    expect(usePinnedAppsStore.getState().loading).toBe(false);
    expect(usePinnedAppsStore.getState().apps.map((a) => a.id)).toEqual([
      "app_2",
      "app_1",
    ]);
  });
});
