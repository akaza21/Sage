import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useWorkbenchStore } from "../../../app/store";
import { useAgentPaneViews } from "../../../workbench/agentPaneViews";
import { ArtifactCards } from "./ArtifactCard";
import type { ArtifactSummary } from "../../artifacts/types";

const initialWorkbench = useWorkbenchStore.getState();

const sampleArtifacts: ArtifactSummary[] = [
  {
    id: "art-plan-1",
    projectId: "proj-1",
    chatId: "chat-1",
    turnId: "turn-1",
    title: "Architecture Plan",
    kind: "markdown",
    summary: "Three-stage migration outline",
    actionable: true,
    version: 3,
    unresolvedAnnotationCount: 2,
    resolvedAnnotationCount: 1,
    createdAt: 1000,
    updatedAt: 2000,
    filePath: null,
  },
];

beforeEach(() => {
  useAgentPaneViews.setState({
    views: [],
    selected: null,
    tab: null,
    opened: 0,
  });
  useWorkbenchStore.setState(
    {
      ...initialWorkbench,
      project: { id: "proj-1", name: "Sage", roots: [] } as never,
      projectTransitioning: false,
      activeTabId: "chat-1",
      tabs: [
        {
          id: "chat-1",
          kind: "chat",
          title: "Chat",
          position: 0,
          pinned: false,
          dirty: false,
        },
      ],
      chatUiById: {},
      activateTab: vi.fn(async () => undefined),
    },
    false,
  );
});

afterEach(() => {
  cleanup();
  useAgentPaneViews.setState({
    views: [],
    selected: null,
    tab: null,
    opened: 0,
  });
  useWorkbenchStore.setState(initialWorkbench, true);
});

describe("ArtifactCard in chat", () => {
  it("opens the artifact in the right pane and triggers Proceed for actionable plans", async () => {
    render(<ArtifactCards chatId="chat-1" artifacts={sampleArtifacts} />);
    expect(screen.getByText("Architecture Plan")).toBeVisible();
    expect(screen.getByText("Document")).toBeVisible();
    expect(screen.getByText("v3")).toBeVisible();
    expect(screen.getByText("2")).toBeVisible();

    const openBtn = screen.getByRole("button", { name: "Open" });
    expect(openBtn).toHaveAttribute("title", "Open in side pane");
    fireEvent.click(openBtn);
    const paneState = useAgentPaneViews.getState();
    expect(paneState.views).toEqual([
      expect.objectContaining({
        chatId: "chat-1",
        kind: "artifact",
        title: "Architecture Plan",
        source: "art-plan-1",
      }),
    ]);
    expect(paneState.selected).toBe(paneState.views[0].id);

    const host = document.createElement("div");
    host.className = "agent-chat-pane";
    host.dataset.chatId = "chat-1";
    const form = document.createElement("form");
    form.className = "composer";
    const submitSpy = vi.fn();
    form.requestSubmit = submitSpy;
    host.appendChild(form);
    document.body.appendChild(host);

    fireEvent.click(screen.getByRole("button", { name: "Proceed" }));
    await waitFor(() => expect(submitSpy).toHaveBeenCalledTimes(1));
    expect(
      useWorkbenchStore.getState().chatUiById["chat-1"]?.composerText,
    ).toBe('Proceed with "Architecture Plan" (v3).');
    host.remove();
  });

  it("renders kind badges and opens Diagram and HTML cards in the side pane on click", () => {
    const items: ArtifactSummary[] = [
      {
        ...sampleArtifacts[0],
        id: "art-diag-1",
        title: "Sequence Flow",
        kind: "diagram",
        actionable: false,
        version: 1,
        unresolvedAnnotationCount: 0,
      },
      {
        ...sampleArtifacts[0],
        id: "art-html-1",
        title: "Interactive Dashboard",
        kind: "html",
        actionable: false,
        version: 2,
        unresolvedAnnotationCount: 0,
      },
    ];
    render(<ArtifactCards chatId="chat-1" artifacts={items} />);

    expect(screen.getByText("Diagram")).toBeVisible();
    expect(screen.getByText("v1")).toBeVisible();
    expect(screen.getByText("HTML")).toBeVisible();
    expect(screen.getByText("v2")).toBeVisible();

    fireEvent.click(screen.getByText("Interactive Dashboard"));
    expect(useAgentPaneViews.getState().views).toEqual([
      expect.objectContaining({
        chatId: "chat-1",
        kind: "artifact",
        title: "Interactive Dashboard",
        source: "art-html-1",
      }),
    ]);
  });
});
