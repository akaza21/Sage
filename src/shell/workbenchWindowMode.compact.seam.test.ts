import { createElement } from "react";
import { fireEvent, render, screen, within } from "@testing-library/react";
import {
  beforeEach,
  afterEach,
  describe,
  expect,
  it,
  onTestFinished,
  vi,
} from "vitest";

import { useAgentArtifactAdmissionStore } from "../shared/state/agentArtifactAdmissionStore";
import { clearAcpProjectionRegistry } from "../features/chat/acp/state/acpProjectionRegistry";
import { useWorkbenchStore } from "../app/store";
import type { AgentArtifactOwner } from "../domain/agentArtifact";
import { settleLazyModules } from "../test/settleLazyModules";
import { seedArtifactOwner as seedSharedArtifactOwner } from "../test/__tests__/workbench";
import { Workbench } from "./Workbench";
import { writeWorkbenchLayout } from "./workbenchLayoutStorage";
import { chatTab, tab } from "../test/__tests__/factories";

vi.mock("../features/chat/ChatSurface", () => ({
  ChatSurface: () =>
    createElement("section", { "aria-label": "Agent chat" }, "Active chat"),
}));

let compactViewport = false;

vi.mock("./useCompactWorkbenchLayout", () => ({
  useCompactWorkbenchLayout: (query?: string) => !query && compactViewport,
}));

const initialState = useWorkbenchStore.getState();
const project = { id: "project-a", name: "A", roots: [] };
const artifactOwner = {
  projectId: "project-a",
  chatId: "chat:b",
  sessionId: "session-b",
} as AgentArtifactOwner;

function seedArtifactOwner(): void {
  seedSharedArtifactOwner(artifactOwner);
}

beforeEach(() => writeWorkbenchLayout({ windowMode: "editor" }));

afterEach(() => {
  localStorage.clear();
  compactViewport = false;
  clearAcpProjectionRegistry();
  useAgentArtifactAdmissionStore.getState().clear();
  useWorkbenchStore.setState(initialState, true);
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

describe("compact workbench window mode seam", () => {
  it("keeps the center interactive when Agent mode replaces an open compact Editor drawer", async () => {
    compactViewport = true;
    useWorkbenchStore.setState({
      project,
      sidebarOpen: true,
      sidebarView: "explorer",
      tabs: [chatTab("chat:b", { title: "Chat: B" })],
      activeTabId: "chat:b",
    });
    const { container } = render(createElement(Workbench));
    await settleLazyModules();
    const center = container.querySelector(".center-region");
    expect(center).toHaveAttribute("inert");
    expect(center).toHaveAttribute("aria-hidden", "true");
    expect(
      screen.getByRole("dialog", { name: "Explorer project tools" }),
    ).toBeInTheDocument();

    await switchWindowMode("Agent");

    expect(screen.queryByRole("dialog")).toBeNull();
    await screen.findByRole("button", {
      name: "Show files & preview · Waiting",
    });
    const agentCenter = container.querySelector(".center-region");
    expect(agentCenter).not.toHaveAttribute("inert");
    expect(agentCenter).not.toHaveAttribute("aria-hidden");

    await switchWindowMode("Editor");

    expect(
      screen.getByRole("dialog", { name: "Explorer project tools" }),
    ).toBeInTheDocument();
    const editorCenter = [...container.querySelectorAll(".center-region")].find(
      (region) => !region.closest("[style*='display: none']"),
    );
    expect(editorCenter).toHaveAttribute("inert");
    expect(editorCenter).toHaveAttribute("aria-hidden", "true");
  });

  it("opens new Agent resources on the right while tabs change", async () => {
    compactViewport = true;
    // Narrow enough that resources open over Chat rather than beside it.
    const originalWidth = window.innerWidth;
    Object.defineProperty(window, "innerWidth", {
      configurable: true,
      value: 680,
    });
    onTestFinished(() => {
      Object.defineProperty(window, "innerWidth", {
        configurable: true,
        value: originalWidth,
      });
    });
    seedArtifactOwner();
    const activateTab = vi.fn(async (tabId: string) => {
      useWorkbenchStore.setState({ activeTabId: tabId });
    });
    useWorkbenchStore.setState({
      project,
      sidebarOpen: true,
      sidebarView: "explorer",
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
    useAgentArtifactAdmissionStore.getState().admit({
      owner: artifactOwner,
      tabId: "file:a",
    });
    const { container } = render(createElement(Workbench));
    await settleLazyModules();
    const center = container.querySelector(".center-region");
    expect(center).toHaveAttribute("inert");

    await switchWindowMode("Agent");

    await vi.waitFor(() => {
      expect(
        screen.getByRole("region", { name: "Agent chat", hidden: true }),
      ).toBeInTheDocument();
    });
    expect(
      screen.getByRole("dialog", { name: "Files & preview" }),
    ).toBeVisible();
    const agentCenter = container.querySelector(".center-region");
    expect(agentCenter).toHaveAttribute("inert");
    expect(agentCenter).toHaveAttribute("aria-hidden", "true");

    fireEvent.click(
      within(
        screen.getByRole("navigation", { name: "Files & preview tabs" }),
      ).getByRole("tab", { name: /current\.ts/ }),
    );
    await settleLazyModules();

    await vi.waitFor(() => {
      expect(activateTab).toHaveBeenLastCalledWith("file:a");
    });
    expect(agentCenter).toHaveAttribute("inert");
    expect(agentCenter).toHaveAttribute("aria-hidden", "true");
    expect(
      screen.getByRole("region", { name: "Agent chat", hidden: true }),
    ).toBeInTheDocument();
  });
});
