import { createElement, type ReactNode } from "react";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useAgentArtifactAdmissionStore } from "../shared/state/agentArtifactAdmissionStore";
import { clearAcpProjectionRegistry } from "../features/chat/acp/state/acpProjectionRegistry";
import { useWorkbenchStore } from "../app/store";
import type { AgentArtifactOwner } from "../domain/agentArtifact";
import { settleLazyModules } from "../test/settleLazyModules";
import { seedArtifactOwner as seedSharedArtifactOwner } from "../test/__tests__/workbench";
import { Workbench } from "./Workbench";
import { writeWorkbenchLayout } from "./workbenchLayoutStorage";
import { tab, chatTab } from "../test/__tests__/factories";

vi.mock("../features/chat/ChatSurface", () => ({
  ChatSurface: ({ paneHeader }: { paneHeader?: ReactNode }) =>
    createElement(
      "section",
      { "aria-label": "Agent chat" },
      paneHeader,
      "Active chat",
    ),
}));

let compactViewport = false;

vi.mock("./useCompactWorkbenchLayout", () => ({
  useCompactWorkbenchLayout: () => compactViewport,
}));

const initialState = useWorkbenchStore.getState();
const project = { id: "project-a", name: "A", roots: [] };
const artifactOwner = {
  projectId: "project-a",
  chatId: "chat:b",
  sessionId: "session-b",
} as AgentArtifactOwner;
const projectListItem = {
  id: project.id,
  name: project.name,
  rootCount: 0,
  lastOpenedAt: 1,
};

function seedArtifactOwner(): void {
  seedSharedArtifactOwner(artifactOwner);
}

async function pumpTransitionResets(times: number) {
  for (let index = 0; index < times; index += 1) {
    await act(async () => {
      useWorkbenchStore.setState({ projectTransitioning: true, error: null });
    });
    await act(async () => {
      useWorkbenchStore.setState({ projectTransitioning: false });
    });
  }
}

beforeEach(() => {
  localStorage.clear();
  clearAcpProjectionRegistry();
});

beforeEach(() => writeWorkbenchLayout({ windowMode: "editor" }));

afterEach(() => {
  localStorage.clear();
  clearAcpProjectionRegistry();
  compactViewport = false;
  useAgentArtifactAdmissionStore.getState().clear();
  useWorkbenchStore.setState(initialState, true);
  vi.unstubAllGlobals();
});

async function switchWindowMode(mode: "Agent" | "Editor") {
  fireEvent.click(
    within(screen.getByRole("radiogroup", { name: "Window mode" })).getByRole(
      "radio",
      { name: mode },
    ),
  );
  await settleLazyModules();
}

describe("Agent center workbench window mode seam", () => {
  it("shows Chat in the Agent center without leaking an Editor-opened File into artifacts", async () => {
    const activateTab = vi.fn(async (tabId: string) => {
      useWorkbenchStore.setState({ activeTabId: tabId });
    });
    useWorkbenchStore.setState({
      project,
      tabs: [
        tab({
          id: "file:a",
          title: "current.ts",
          resource: { rootId: "root-a", relativePath: "src/current.ts" },
        }),
        chatTab("chat:b", { title: "Chat: B", position: 1 }),
      ],
      activeTabId: "file:a",
      loadEditor: vi.fn(async () => undefined),
      activateTab,
    });
    render(createElement(Workbench));
    await settleLazyModules();
    expect(
      await screen.findByText("Loading src/current.ts…"),
    ).toBeInTheDocument();

    await switchWindowMode("Agent");
    // Agent surfaces are lazy. Settle that module under React act before
    // asserting ownership, rather than relying on suite-load polling.
    await act(async () => {
      await vi.dynamicImportSettled();
    });

    await vi.waitFor(() => {
      expect(
        screen.getByRole("region", { name: "Agent chat" }),
      ).toBeInTheDocument();
    });
    expect(screen.queryByText("Loading src/current.ts…")).toBeNull();
    expect(
      screen.getByRole("button", { name: "Show files & preview · Waiting" }),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("complementary", { name: "Files & preview" }),
    ).toBeNull();
    expect(screen.queryByRole("tab", { name: /current\.ts/ })).toBeNull();
    expect(activateTab).not.toHaveBeenCalled();
  });

  it("opens an unsent draft for the Agent center when no Chat tab exists to activate", async () => {
    useWorkbenchStore.setState({
      project,
      tabs: [
        tab({
          id: "diff:a",
          kind: "diff",
          title: "changed.ts",
          resource: { rootId: "root-a", relativePath: "src/changed.ts" },
        }),
      ],
      activeTabId: "diff:a",
      loadDiff: vi.fn(async () => undefined),
    });
    render(createElement(Workbench));
    await settleLazyModules();

    await switchWindowMode("Agent");

    await vi.waitFor(() => {
      expect(useWorkbenchStore.getState().newChatDraft?.targetProjectId).toBe(
        project.id,
      );
      expect(useWorkbenchStore.getState().tabs.map((t) => t.id)).toEqual([
        "diff:a",
      ]);
    });
  });

  it("keeps Chat in the Agent center when a Diff or File artifact tab is selected", async () => {
    vi.stubGlobal("innerWidth", 1280);
    seedArtifactOwner();
    const activateTab = vi.fn(async (tabId: string) => {
      useWorkbenchStore.setState({ activeTabId: tabId });
    });
    useWorkbenchStore.setState({
      project,
      tabs: [
        tab({
          id: "file:a",
          title: "current.ts",
          resource: { rootId: "root-a", relativePath: "src/current.ts" },
        }),
        tab({
          id: "diff:d",
          kind: "diff",
          title: "changed.ts",
          position: 1,
          resource: { rootId: "root-a", relativePath: "src/changed.ts" },
        }),
        chatTab("chat:b", { title: "Chat: B", position: 2 }),
      ],
      activeTabId: "file:a",
      loadEditor: vi.fn(async () => undefined),
      loadDiff: vi.fn(async () => undefined),
      activateTab,
    });
    useAgentArtifactAdmissionStore.getState().admit({
      owner: artifactOwner,
      tabId: "file:a",
    });
    useAgentArtifactAdmissionStore.getState().admit({
      owner: artifactOwner,
      tabId: "diff:d",
    });
    render(createElement(Workbench));
    await settleLazyModules();

    const modeToggle = screen.getByRole("radiogroup", { name: "Window mode" });
    const agentControl = within(modeToggle).getByRole("radio", {
      name: "Agent",
    });
    fireEvent.click(agentControl);
    await settleLazyModules();

    await vi.waitFor(() => {
      expect(screen.getByRole("region", { name: "Agent chat" }));
    });
    expect(activateTab).not.toHaveBeenCalled();

    const artifactStrip = within(
      screen.getByRole("navigation", { name: "Files & preview tabs" }),
    );
    fireEvent.click(artifactStrip.getByRole("tab", { name: /changed\.ts/ }));
    await settleLazyModules();

    await vi.waitFor(() => {
      expect(activateTab).toHaveBeenLastCalledWith("diff:d");
    });
    expect(agentControl).toBeChecked();
    expect(screen.getByRole("region", { name: "Agent chat" }));

    fireEvent.click(artifactStrip.getByRole("tab", { name: /current\.ts/ }));
    await settleLazyModules();

    await vi.waitFor(() => {
      expect(activateTab).toHaveBeenLastCalledWith("file:a");
    });
    expect(activateTab).toHaveBeenCalledTimes(2);
    expect(agentControl).toBeChecked();
    expect(
      await screen.findByText("Loading src/current.ts…"),
    ).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Agent chat" }));
  });

  it("restores Chat as the Agent center once a project transition completes", async () => {
    const activateTab = vi.fn(async (tabId: string) => {
      if (useWorkbenchStore.getState().projectTransitioning) return;
      useWorkbenchStore.setState({ activeTabId: tabId });
    });
    const createChat = vi.fn(async () => ({ status: "not-created" as const }));
    const nextProject = { id: "project-b", name: "B", roots: [] };
    useWorkbenchStore.setState({
      project,
      tabs: [chatTab("chat:a", { title: "Chat: A" })],
      activeTabId: "chat:a",
      activateTab,
      createChat,
    });
    render(createElement(Workbench));
    await settleLazyModules();

    await switchWindowMode("Agent");
    await vi.waitFor(() => {
      expect(
        screen.getByRole("region", { name: "Agent chat" }),
      ).toBeInTheDocument();
    });

    await act(async () => {
      useWorkbenchStore.setState({ projectTransitioning: true });
    });
    await act(async () => {
      useWorkbenchStore.setState({
        project: nextProject,
        projectGeneration: initialState.projectGeneration + 1,
        tabs: [
          tab({
            id: "file:b",
            title: "after.ts",
            resource: { rootId: "root-b", relativePath: "src/after.ts" },
          }),
          chatTab("chat:b", { title: "Chat: B", position: 1 }),
        ],
        activeTabId: "file:b",
      });
    });

    expect(activateTab).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState().activeTabId).toBe("file:b");
    expect(
      screen.getByRole("region", { name: "Agent chat" }),
    ).toBeInTheDocument();

    await act(async () => {
      useWorkbenchStore.setState({
        projectTransitioning: false,
        projectGeneration: initialState.projectGeneration + 2,
      });
    });

    await vi.waitFor(() => {
      expect(
        screen.getByRole("region", { name: "Agent chat" }),
      ).toBeInTheDocument();
    });
    expect(useWorkbenchStore.getState().activeTabId).toBe("file:b");
    expect(activateTab).not.toHaveBeenCalled();
    expect(createChat).not.toHaveBeenCalled();
  });

  it("preserves the unsent draft when transitions reset without creating a Chat", async () => {
    useWorkbenchStore.setState({
      project,
      tabs: [
        tab({
          id: "diff:a",
          kind: "diff",
          title: "changed.ts",
          resource: { rootId: "root-a", relativePath: "src/changed.ts" },
        }),
      ],
      activeTabId: "diff:a",
      loadDiff: vi.fn(async () => undefined),
    });
    render(createElement(Workbench));
    await settleLazyModules();

    await switchWindowMode("Agent");

    await vi.waitFor(() => {
      expect(useWorkbenchStore.getState().newChatDraft?.targetProjectId).toBe(
        project.id,
      );
      expect(useWorkbenchStore.getState().projectTransitioning).toBe(false);
    });
    const draft = useWorkbenchStore.getState().newChatDraft;
    await pumpTransitionResets(3);
    expect(useWorkbenchStore.getState().newChatDraft).toBe(draft);
    expect(useWorkbenchStore.getState().tabs.map((t) => t.id)).toEqual([
      "diff:a",
    ]);
  });

  it("shows only the selected Agent chat when two chat tabs are open", async () => {
    useWorkbenchStore.setState({
      project,
      tabs: [
        chatTab("chat:a", { title: "Chat: A" }),
        chatTab("chat:b", { title: "Chat: B", position: 1 }),
      ],
      activeTabId: "chat:a",
    });
    render(createElement(Workbench));
    await settleLazyModules();

    await switchWindowMode("Agent");

    await vi.waitFor(() => {
      expect(
        screen.getByRole("region", { name: "Chat pane A" }),
      ).toBeInTheDocument();
    });
    const paneA = screen.getByRole("region", { name: "Chat pane A" });
    expect(screen.queryByRole("region", { name: "Chat pane B" })).toBeNull();
    expect(
      within(paneA).getByRole("region", { name: "Agent chat" }),
    ).toBeInTheDocument();
    expect(
      screen.queryByText(/stays open beside the focused chat/i),
    ).toBeNull();
    expect(screen.queryByText("Turn continues in the background.")).toBeNull();
  });

  it("keeps the Agent file open when toggling back to Editor", async () => {
    const activateTab = vi.fn(async (tabId: string) => {
      useWorkbenchStore.setState({ activeTabId: tabId });
    });
    useWorkbenchStore.setState({
      project,
      projects: [projectListItem],
      tabs: [
        tab({
          id: "file:a",
          title: "current.ts",
          resource: { rootId: "root-a", relativePath: "src/current.ts" },
        }),
        chatTab("chat:b", { title: "Chat: B", position: 1 }),
      ],
      activeTabId: "file:a",
      loadEditor: vi.fn(async () => undefined),
      activateTab,
    });
    render(createElement(Workbench));
    await settleLazyModules();
    expect(
      await screen.findByText("Loading src/current.ts…"),
    ).toBeInTheDocument();

    await switchWindowMode("Agent");
    await vi.waitFor(() => {
      expect(screen.getByRole("region", { name: "Agent chat" }));
    });

    fireEvent.click(
      screen.getByRole("button", { name: /^Open chat B(?:,|$)/ }),
    );
    await settleLazyModules();
    await vi.waitFor(() => {
      expect(activateTab).toHaveBeenCalledWith("chat:b");
    });

    await switchWindowMode("Editor");

    await vi.waitFor(() => {
      expect(activateTab).toHaveBeenLastCalledWith("file:a");
    });
    expect(
      await screen.findByText("Loading src/current.ts…"),
    ).toBeInTheDocument();
  });

  it("does not steal an active File artifact after a transition flag reset", async () => {
    const activateTab = vi.fn(async (tabId: string) => {
      useWorkbenchStore.setState({ activeTabId: tabId });
    });
    useWorkbenchStore.setState({
      project,
      tabs: [
        tab({
          id: "file:a",
          title: "current.ts",
          resource: { rootId: "root-a", relativePath: "src/current.ts" },
        }),
        chatTab("chat:b", { title: "Chat: B", position: 1 }),
      ],
      activeTabId: "file:a",
      loadEditor: vi.fn(async () => undefined),
      activateTab,
    });
    render(createElement(Workbench));
    await settleLazyModules();

    await switchWindowMode("Agent");

    await vi.waitFor(() => {
      expect(screen.getByRole("region", { name: "Agent chat" }));
    });
    expect(activateTab).not.toHaveBeenCalled();
    await pumpTransitionResets(3);
    expect(activateTab).not.toHaveBeenCalled();
    expect(useWorkbenchStore.getState().activeTabId).toBe("file:a");
  });
});
