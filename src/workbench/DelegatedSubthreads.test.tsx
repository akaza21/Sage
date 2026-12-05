import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { useWorkbenchStore } from "../app/store";
import { useSideChatState } from "../shared/state/sideChatState";
import {
  OverviewSubthreadsSection,
  SubthreadRailList,
  useDelegatedSubthreadsStore,
  type DelegatedSubthreadSummary,
} from "./DelegatedSubthreads";

const sampleSubthreads: DelegatedSubthreadSummary[] = [
  {
    childChatId: "sub-audit-1",
    projectId: "proj-1",
    parentChatId: "chat-root",
    rootChatId: "chat-root",
    title: "Security Audit",
    role: "reviewer",
    depth: 1,
    bindingId: "claude-code-sdk",
    modelId: "opus-5.5",
    accessMode: "readOnly",
    workspaceMode: "readOnly",
    status: "working",
    turnCount: 2,
    changedFilesCount: 1,
    needsApproval: true,
    needsInput: false,
    createdAt: 100,
    updatedAt: 200,
  },
  {
    childChatId: "sub-tests-2",
    projectId: "proj-1",
    parentChatId: "chat-root",
    rootChatId: "chat-root",
    title: "Run Benchmarks",
    role: "verifier",
    depth: 1,
    bindingId: "codex-app-server",
    modelId: "gpt-5.4",
    accessMode: "readOnly",
    workspaceMode: "readOnly",
    status: "completed",
    turnCount: 1,
    changedFilesCount: 0,
    needsApproval: false,
    needsInput: false,
    createdAt: 101,
    updatedAt: 201,
  },
];

describe("DelegatedSubthreads", () => {
  it("renders nested sub-threads auto-expanded when active or awaiting approval and supports Split beside parent", async () => {
    const activateTab = vi.fn();
    useWorkbenchStore.setState({
      project: {
        id: "proj-1",
        name: "Sage",
        roots: [],
      },
      tabs: [
        {
          id: "chat-root",
          kind: "chat",
          title: "Chat: Main",
          position: 0,
          pinned: false,
          dirty: false,
          status: "idle",
          updatedAt: 1,
        },
      ],
      activateTab,
    });
    useDelegatedSubthreadsStore.setState({
      byProject: { "proj-1": sampleSubthreads },
      loadedProjects: { "proj-1": true },
    });

    render(
      <SubthreadRailList
        projectId="proj-1"
        parentChatId="chat-root"
        activeTabId="chat-root"
        items={sampleSubthreads}
      />,
    );

    expect(screen.getByText("1 needs approval")).toBeInTheDocument();
    expect(screen.getByText("Security Audit")).toBeInTheDocument();
    expect(screen.getByText("reviewer")).toBeInTheDocument();
    expect(screen.getByText("Run Benchmarks")).toBeInTheDocument();

    fireEvent.click(
      screen.getByRole("button", { name: "Open Security Audit beside parent" }),
    );
    expect(useSideChatState.getState().pairedSub).toEqual({
      id: "sub-audit-1",
      projectId: "proj-1",
      parentChatId: "chat-root",
    });
    expect(activateTab).toHaveBeenCalledWith("sub-audit-1");

    // Toggle collapse hides child rows while keeping summary pill.
    fireEvent.click(screen.getByRole("button", { name: /Sub-threads/i }));
    expect(screen.queryByText("Security Audit")).toBeNull();
  });

  it("shows Overview Sub-threads rollup with Open, Split, and Stop actions", () => {
    useDelegatedSubthreadsStore.setState({
      byProject: { "proj-1": sampleSubthreads },
      loadedProjects: { "proj-1": true },
    });
    const onDone = vi.fn();
    render(
      <OverviewSubthreadsSection
        projectId="proj-1"
        parentChatId="chat-root"
        items={sampleSubthreads}
        onDone={onDone}
      />,
    );

    expect(screen.getByText("Sub-threads (2)")).toBeInTheDocument();
    expect(screen.getByText("Security Audit")).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "Stop Security Audit" }),
    );
    const updated =
      useDelegatedSubthreadsStore.getState().byProject["proj-1"]?.[0];
    expect(updated?.status).toBe("cancelled");
  });
});
