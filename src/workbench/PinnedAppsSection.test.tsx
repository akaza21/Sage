import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { acpProjectionStoreFor } from "../app/acpProjectionRegistry";
import {
  agentArtifactFollowRecordFor,
  useAgentArtifactFollowStore,
} from "../app/agentArtifactFollowStore";
import { clearAgentChatOwner, pinAgentChatOwner } from "../app/agentChatOwner";
import {
  SAGE_BROWSER_TAB_DRAG_MIME,
  usePinnedAppsStore,
} from "../app/pinnedAppsStore";
import { useWorkbenchStore } from "../app/store";
import type { AgentArtifactOwner } from "../domain/agentArtifact";
import BrowserPinControl from "../features/browser/BrowserPinControl";
import type {
  PinnedAppAccess,
  PinnedAppScope,
  PinnedAppView,
} from "../ports/nativePinnedAppsPort";
import { useAgentChangesState } from "./agentChangesState";
import { useAgentPaneViewsFor } from "./agentPaneViews";
import { AgentRailAppsSection } from "./AgentRailAppsSection";
import {
  resetAgentRailViewPrefs,
  toggleAgentRailSection,
} from "./agentRailViewPrefs";
import { PinnedAppsSection } from "./PinnedAppsSection";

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
      const created: PinnedAppView = {
        id: `app_${apps.length + 1}`,
        title: input.title ?? "GitHub",
        url: input.url ?? "https://github.com",
        allowedOrigin: new URL(input.url ?? "https://github.com").origin,
        iconKind: "monogram",
        iconValue: (input.title ?? "G").slice(0, 1).toUpperCase(),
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
    if (cmd === "browser_pinned_app_reorder") {
      const orderedIds = args.orderedIds as string[];
      const byId = new Map(apps.map((item) => [item.id, item]));
      apps = orderedIds
        .map((id, sortOrder) => {
          const item = byId.get(id);
          return item ? { ...item, sortOrder } : null;
        })
        .filter((item): item is PinnedAppView => item !== null);
      return [...apps];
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

afterEach(() => {
  cleanup();
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  clearAgentChatOwner();
  resetAgentRailViewPrefs();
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

describe("PinnedAppsSection", () => {
  it("pins a dragged browser tab onto the sidebar Apps dropzone and clears thread ownership", async () => {
    const { calls } = installFakeNativeIpc([]);
    useWorkbenchStore.setState({
      tabs: [
        {
          id: "browser-5",
          kind: "browser",
          title: "Gmail",
          position: 0,
          pinned: false,
          dirty: false,
          browserUrl: "https://mail.google.com/mail/u/0/#inbox",
          ownerChatId: "chat-a",
        } as never,
      ],
    });
    render(
      <PinnedAppsSection
        currentProjectId="proj-1"
        addOpen={false}
        onAddOpenChange={() => undefined}
      />,
    );
    const dropzone = await screen.findByTestId("pinned-apps-dropzone");
    const payload = JSON.stringify({
      tabId: "browser-5",
      url: "https://mail.google.com/mail/u/0/#inbox",
      title: "Gmail",
    });
    const dataTransfer = {
      types: [SAGE_BROWSER_TAB_DRAG_MIME],
      dropEffect: "none",
      getData: (mime: string) =>
        mime === SAGE_BROWSER_TAB_DRAG_MIME ? payload : "",
    };
    fireEvent.dragOver(dropzone, { dataTransfer });
    fireEvent.drop(dropzone, { dataTransfer });

    await waitFor(() => {
      expect(screen.getByText("Gmail")).toBeInTheDocument();
    });
    expect(calls.some((call) => call.cmd === "browser_pinned_app_pin")).toBe(
      true,
    );
    const tab = useWorkbenchStore
      .getState()
      .tabs.find((item) => item.id === "browser-5") as
      (Record<string, unknown> & { id: string }) | undefined;
    expect(tab && "ownerChatId" in tab).toBe(false);
  });

  it("allows adding a preset app via the Add popover, cycling access, and unpinning from menu", async () => {
    installFakeNativeIpc([]);
    let openState = true;
    const { rerender } = render(
      <PinnedAppsSection
        currentProjectId="proj-1"
        addOpen={openState}
        onAddOpenChange={(next) => {
          openState = next;
        }}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "GitHub" }));
    fireEvent.click(screen.getByRole("button", { name: "Pin & Open" }));

    await waitFor(() => {
      expect(screen.getByText("GitHub")).toBeInTheDocument();
    });
    rerender(
      <PinnedAppsSection
        currentProjectId="proj-1"
        addOpen={false}
        onAddOpenChange={() => undefined}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Manage GitHub" }));
    fireEvent.click(screen.getByRole("menuitem", { name: /Agent access/i }));
    await waitFor(() => {
      expect(screen.getByText("Auto")).toBeInTheDocument();
    });

    fireEvent.click(screen.getByRole("button", { name: "Manage GitHub" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Unpin" }));
    await waitFor(() => {
      expect(screen.queryByText("GitHub")).not.toBeInTheDocument();
    });
  });

  it("focuses an already-open pinned app across threads, preserves live URL/title, clears overlays, and expands a collapsed pane", async () => {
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
      tabs: [
        {
          id: "browser-5",
          kind: "browser",
          title: "Sent Mail - Gmail",
          position: 0,
          pinned: false,
          dirty: false,
          browserUrl: "https://mail.google.com/mail/u/0/#sent",
          ownerChatId: "chat-a",
        } as never,
        {
          id: "file-1",
          kind: "file",
          title: "README.md",
          position: 1,
          pinned: false,
          dirty: false,
        },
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
        <PinnedAppsSection
          currentProjectId="proj-1"
          addOpen={false}
          onAddOpenChange={() => undefined}
        />
      </>,
    );
    const gmailButton = await screen.findByRole("button", {
      name: "Open Gmail",
    });
    fireEvent.click(gmailButton);

    await waitFor(() => {
      expect(useWorkbenchStore.getState().activeTabId).toBe("browser-5");
    });
    expect(useAgentChangesState.getState().selected).toBe(false);
    expect(onExpandedChange).toHaveBeenCalledWith(true);
    const followRecord = agentArtifactFollowRecordFor(
      useAgentArtifactFollowStore.getState().records,
      owner,
    );
    expect(followRecord?.mode).toBe("pinned");
    expect(followRecord?.selected).toEqual({ kind: "tab", tabId: "browser-5" });
    const tab = useWorkbenchStore
      .getState()
      .tabs.find((item) => item.id === "browser-5") as
      | (Record<string, unknown> & {
          id: string;
          title: string;
          browserUrl?: string;
        })
      | undefined;
    expect(tab && "ownerChatId" in tab).toBe(false);
    expect(tab?.title).toBe("Sent Mail - Gmail");
    expect(tab?.browserUrl).toBe("https://mail.google.com/mail/u/0/#sent");
  });

  it("expands a collapsed Apps rail section when clicking the Pin web app button", async () => {
    installFakeNativeIpc([]);
    toggleAgentRailSection("apps");
    render(<AgentRailAppsSection currentProjectId="proj-1" />);
    expect(screen.queryByTestId("pinned-apps-dropzone")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Pin web app" }));
    await waitFor(() => {
      expect(screen.getByLabelText("App URL")).toBeInTheDocument();
    });
  });

  it("pins, updates, dismisses on Escape, and unpins an active browser tab via BrowserPinControl", async () => {
    installFakeNativeIpc([]);
    render(
      <BrowserPinControl
        tabId="browser-9"
        projectId="proj-1"
        url="https://linear.app/team"
        title="Linear"
        disabled={false}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Pin to sidebar" }));
    const nameInput = await screen.findByLabelText("Sidebar name");
    expect((nameInput as HTMLInputElement).value).toBe("Linear");

    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Pin to sidebar" }));
    fireEvent.change(screen.getByLabelText("Sidebar name"), {
      target: { value: "Linear Issues" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Pin" }));

    await waitFor(() => {
      expect(
        screen.getByRole("button", { name: "Pinned to sidebar" }),
      ).toBeInTheDocument();
    });

    fireEvent.click(screen.getByRole("button", { name: "Pinned to sidebar" }));
    fireEvent.click(screen.getByRole("button", { name: "Unpin" }));
    await waitFor(() => {
      expect(
        screen.getByRole("button", { name: "Pin to sidebar" }),
      ).toBeInTheDocument();
    });
  });

  it("falls back to workbench project id in BrowserPinControl for sessionless chats", async () => {
    const { calls } = installFakeNativeIpc([]);
    useWorkbenchStore.setState({
      project: { id: "proj-sessionless", name: "Sage", roots: [] } as never,
    });
    render(
      <BrowserPinControl
        tabId="browser-12"
        projectId={null}
        url="https://docs.rs"
        title="Docs.rs"
        disabled={false}
      />,
    );

    await waitFor(() => {
      expect(
        calls.some(
          (call) =>
            call.cmd === "browser_pinned_apps_list" &&
            call.args.projectId === "proj-sessionless",
        ),
      ).toBe(true);
    });

    fireEvent.click(screen.getByRole("button", { name: "Pin to sidebar" }));
    const scopeSelect = await screen.findByLabelText("Scope");
    fireEvent.change(scopeSelect, { target: { value: "project" } });
    fireEvent.click(screen.getByRole("button", { name: "Pin" }));

    await waitFor(() => {
      expect(
        calls.some(
          (call) =>
            call.cmd === "browser_pinned_app_pin" &&
            (call.args.input as { scope?: string; projectId?: string })
              .scope === "project" &&
            (call.args.input as { scope?: string; projectId?: string })
              .projectId === "proj-sessionless",
        ),
      ).toBe(true);
    });
  });
});
