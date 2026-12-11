import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  acpProjectionStoreFor,
  clearAcpProjectionRegistry,
} from "../../features/chat/acp/state/acpProjectionRegistry";
import { clearAgentChatOwner } from "../../shared/state/agentChatOwner";
import {
  clearEditorReviewSession,
  enterEditorReviewSession,
  MAX_EDITOR_REVIEW_FILES,
  useEditorReviewScopeStore,
} from "../../features/chat/state/editorReviewScopeStore";
import { openReviewInEditor } from "./editorReviewLazy";
import { useWorkbenchStore } from "../../app/store";
import type {
  AcpChatPage,
  ProjectGeneration,
  ProjectionRevision,
  RuntimeEpoch,
  SageAgentSessionId,
  SageChatId,
  SageItemId,
  SageProjectId,
  SageTurnId,
} from "../../domain/acp";
import type { AgentDiffRef } from "../../domain/agentDiff";
import { diffLineCommentContext } from "../../domain/attachedContext";
import { diffCacheKey } from "../../domain/diffIdentity";
import type { WorkbenchTab } from "../../domain/chat";
import type { ProjectSummary } from "../../domain/project";
import type { FileChange } from "../../domain/repository";
import type { ResourceRef } from "../../domain/resource";
import { ActiveEditorCanvas } from "../ActiveEditorCanvas";
import { EditorChatPopover } from "./EditorChatPopover";
import { registerWorkbenchSurfaces } from "../registeredSurfaces";
import { SourceControlView } from "../sourceControl/SourceControlView";
import { chatTab as makeChatTab, tab } from "../../test/__tests__/factories";

registerWorkbenchSurfaces();

const initialWorkbenchState = useWorkbenchStore.getState();

const PROJECT: ProjectSummary = {
  id: "proj-1",
  name: "Sage",
  roots: [
    {
      id: "root-a",
      name: "Sage",
      ordinal: 0,
      availability: "available",
      message: null,
    },
  ],
};

const FILE_A: ResourceRef = { rootId: "root-a", relativePath: "src/a.ts" };
const FILE_B: ResourceRef = { rootId: "root-a", relativePath: "src/b.ts" };
const FILE_C: ResourceRef = { rootId: "root-a", relativePath: "src/c.ts" };
const FILE_COMMITTED: ResourceRef = {
  rootId: "root-a",
  relativePath: "src/committed.ts",
};
const FILE_UNRELATED: ResourceRef = {
  rootId: "root-a",
  relativePath: "src/unrelated.ts",
};

const DIGEST_A = "a".repeat(64);
const DIFF_REF_A: AgentDiffRef = {
  projectId: "proj-1" as SageProjectId,
  chatId: "chat-1" as SageChatId,
  sessionId: "sess-1" as SageAgentSessionId,
  runtimeEpoch: "1" as RuntimeEpoch,
  turnId: "turn-1" as SageTurnId,
  itemId: "item-1" as SageItemId,
  diffOrdinal: 0,
  snapshotRevision: "1",
  rootId: "root-a",
  relativePath: "src/a.ts",
  contentDigest: DIGEST_A,
};

function makeChatPage(): AcpChatPage {
  return {
    projectId: "proj-1" as SageProjectId,
    chatId: "chat-1" as SageChatId,
    projectionRevision: "1" as ProjectionRevision,
    currentSessionId: "sess-1" as SageAgentSessionId,
    sessions: [
      {
        id: "sess-1" as SageAgentSessionId,
        bindingId: "binding-1",
        harnessId: "codex",
        modelId: "gpt-5",
        runtimeEpoch: "1" as RuntimeEpoch,
        state: "idle",
        capabilities: {
          streaming: true,
          cancel: true,
          modes: false,
          configOptions: false,
          sessionActions: [],
          modelChangeDuringTurn: false,
          imageInput: false,
          goal: { supported: false, editable: false },
        },
        createdAt: "2026-12-03T10:00:00Z",
        updatedAt: "2026-12-03T10:00:00Z",
      },
    ],
    turns: [
      {
        id: "turn-1" as SageTurnId,
        sessionId: "sess-1" as SageAgentSessionId,
        ordinal: 1,
        state: "completed",
        userText: "Refactor review flow",
        startedAt: "2026-12-03T10:00:00Z",
        completedAt: "2026-12-03T10:00:05Z",
        items: [
          {
            id: "item-1" as SageItemId,
            kind: "fileChange",
            lifecycle: "completed",
            path: "src/a.ts",
            rootId: "root-a",
            relativePath: "src/a.ts",
            operation: "updated",
            summary: "Updated src/a.ts",
            pairState: "available",
            snapshotRevision: "1",
            oldBytes: 12,
            newBytes: 24,
            contentDigest: DIGEST_A,
          },
        ],
      },
    ],
    hasMore: false,
    nextCursor: null,
  } as unknown as AcpChatPage;
}

function makeChanges(): FileChange[] {
  return [
    {
      resource: FILE_A,
      indexStatus: "modified",
      worktreeStatus: "unchanged",
      additions: 4,
      deletions: 1,
    },
    {
      resource: FILE_B,
      indexStatus: "unchanged",
      worktreeStatus: "modified",
      additions: 6,
      deletions: 2,
    },
    {
      resource: FILE_C,
      indexStatus: "unchanged",
      worktreeStatus: "added",
      additions: 10,
      deletions: 0,
    },
    {
      resource: FILE_UNRELATED,
      indexStatus: "unchanged",
      worktreeStatus: "modified",
      additions: 1,
      deletions: 1,
    },
  ];
}

function seedWorkbench(overrides: Partial<typeof initialWorkbenchState> = {}) {
  const chatTab: WorkbenchTab = makeChatTab("chat-1", {
    title: "Refactor review flow",
  });
  useWorkbenchStore.setState({
    phase: "ready",
    project: PROJECT,
    projectGeneration: 1,
    nativeTransitionEpoch: 1,
    projectTransitioning: false,
    tabs: [chatTab],
    activeTabId: chatTab.id,
    selectedRootId: "root-a",
    selectedResource: null,
    sidebarOpen: true,
    sidebarView: "sourceControl",
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "ready",
    repositoryRefs: [{ rootId: "root-a", relativePath: "" }],
    repositorySummaries: [],
    selectedRepository: { rootId: "root-a", relativePath: "" },
    repositories: {
      roots: [
        {
          rootId: "root-a",
          state: "repository",
          branch: "feat/optc",
          changes: makeChanges(),
          truncated: false,
          elapsedMs: 4,
          message: null,
        },
      ],
      truncated: false,
      elapsedMs: 4,
    },
    loadRepositoryInventory: vi.fn(async () => undefined),
    loadDiff: vi.fn(async () => undefined),
    revealFile: vi.fn(async () => undefined),
    flushActiveEditor: vi.fn(async () => undefined),
    ...overrides,
  });
}

afterEach(() => {
  clearEditorReviewSession();
  clearAgentChatOwner();
  clearAcpProjectionRegistry();
  useWorkbenchStore.setState(initialWorkbenchState, true);
});

describe("Option C Editor review flow", () => {
  it("keeps plain Editor mode 100% stock with zero review chrome when session is null", () => {
    const diffTab: WorkbenchTab = tab({
      id: "diff:root-a:src/a.ts",
      kind: "diff",
      title: "a.ts",
      position: 1,
      resource: FILE_A,
    });
    const cacheKey = diffCacheKey(undefined, FILE_A);
    seedWorkbench({
      tabs: [makeChatTab("chat-1"), diffTab],
      activeTabId: diffTab.id,
      diffs: {
        [cacheKey]: {
          phase: "ready",
          value: {
            resource: FILE_A,
            binary: false,
            truncated: false,
            hunks: [
              {
                header: "@@ -1 +1 @@",
                lines: [
                  {
                    kind: "added",
                    oldLine: null,
                    newLine: 1,
                    text: "export const plain = true;",
                  },
                ],
              },
            ],
          },
        },
      },
    });

    expect(useEditorReviewScopeStore.getState().session).toBeNull();

    const scm = render(<SourceControlView />);
    expect(
      scm.queryByRole("region", { name: "Review changes filter" }),
    ).toBeNull();
    expect(scm.queryByText(/This turn/i)).toBeNull();
    expect(
      scm.getByRole("button", { name: "Open diff for src/unrelated.ts" }),
    ).toBeVisible();
    scm.unmount();

    const canvas = render(<ActiveEditorCanvas onOpenAgent={vi.fn()} />);
    expect(
      canvas.queryByRole("region", { name: "Chat diff review navigation" }),
    ).toBeNull();
    expect(canvas.queryByRole("button", { name: /Comment on/i })).toBeNull();
    canvas.unmount();

    const popover = render(<EditorChatPopover />);
    expect(popover.container.firstChild).toBeNull();
  });

  it("filters Source Control by This turn / This chat / All Git, shows Committed in turn, and keeps Git actions unblocked", async () => {
    const mutateRepositoryFile = vi.fn(async () => true);
    const openDiff = vi.fn(async () => undefined);
    seedWorkbench({ mutateRepositoryFile, openDiff });

    enterEditorReviewSession({
      projectId: "proj-1",
      chatId: "chat-1",
      sessionId: "sess-1",
      turnId: "turn-1",
      scope: "thisTurn",
      turnFiles: [
        { resource: FILE_A, inTurn: true },
        { resource: FILE_B, inTurn: true },
        { resource: FILE_COMMITTED, inTurn: true, committedInTurn: true },
      ],
      chatFiles: [
        { resource: FILE_A, inTurn: true },
        { resource: FILE_B, inTurn: true },
        { resource: FILE_C, inTurn: false },
        { resource: FILE_COMMITTED, inTurn: true, committedInTurn: true },
      ],
      files: [],
    });

    render(<SourceControlView />);

    await waitFor(() => {
      expect(
        screen.getByRole("region", { name: "Review changes filter" }),
      ).toBeVisible();
    });

    expect(
      screen.getByRole("button", { name: /This turn\s*\(3\)/i }),
    ).toHaveAttribute("aria-pressed", "true");
    expect(
      screen.getByRole("button", { name: /This chat\s*\(4\)/i }),
    ).toBeVisible();
    expect(
      screen.getByRole("button", { name: /All Git\s*\(4\)/i }),
    ).toBeVisible();

    // Unrelated and earlier-turn files are filtered out in This turn scope.
    expect(
      screen.getByRole("button", { name: "Open diff for src/a.ts" }),
    ).toBeVisible();
    expect(
      screen.getByRole("button", { name: "Open diff for src/b.ts" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "Open diff for src/c.ts" }),
    ).toBeNull();
    expect(
      screen.queryByRole("button", { name: "Open diff for src/unrelated.ts" }),
    ).toBeNull();

    // Committed in turn subgroup is read-only and separate from live groups.
    expect(screen.getByText("Committed in turn")).toBeVisible();
    expect(
      screen.getByRole("button", {
        name: "Open committed change src/committed.ts",
      }),
    ).toBeVisible();

    // Live Git stage/unstage actions remain 100% unblocked.
    fireEvent.click(
      screen.getByRole("button", { name: "Stage src/b.ts in Sage" }),
    );
    expect(mutateRepositoryFile).toHaveBeenCalledWith(FILE_B, "stage");

    fireEvent.click(
      screen.getByRole("button", { name: "Unstage src/a.ts in Sage" }),
    );
    expect(mutateRepositoryFile).toHaveBeenCalledWith(FILE_A, "unstage");

    // Clicking a file updates activePath and opens its diff.
    fireEvent.click(
      screen.getByRole("button", { name: "Open diff for src/b.ts" }),
    );
    await waitFor(() => {
      expect(useEditorReviewScopeStore.getState().session?.activePath).toBe(
        "src/b.ts",
      );
      expect(openDiff).toHaveBeenCalledWith(FILE_B, {
        rootId: "root-a",
        relativePath: "",
      });
    });

    // Switching to This chat reveals src/c.ts while still hiding unrelated.ts.
    fireEvent.click(screen.getByRole("button", { name: /This chat\s*\(4\)/i }));
    expect(
      screen.getByRole("button", { name: "Open diff for src/c.ts" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "Open diff for src/unrelated.ts" }),
    ).toBeNull();

    // Switching to All Git reveals unrelated.ts and disables the clear-filter button.
    fireEvent.click(screen.getByRole("button", { name: /All Git\s*\(4\)/i }));
    expect(
      screen.getByRole("button", { name: "Open diff for src/unrelated.ts" }),
    ).toBeVisible();
    expect(
      screen.getByRole("button", { name: "Clear review filter" }),
    ).toBeDisabled();

    // Switching back to This turn then clicking Clear review filter resets to All Git
    // without destroying the active review session.
    fireEvent.click(screen.getByRole("button", { name: /This turn/i }));
    fireEvent.click(
      screen.getByRole("button", { name: "Clear review filter" }),
    );
    expect(useEditorReviewScopeStore.getState().session?.scope).toBe("allGit");
    expect(
      screen.getByRole("region", { name: "Review changes filter" }),
    ).toBeVisible();
    expect(
      screen.getByRole("button", { name: "Open diff for src/unrelated.ts" }),
    ).toBeVisible();
  });

  it("steps Prev/Next across reviewed Diff tabs and keeps selectedResource following", async () => {
    const onOpenAgent = vi.fn();
    const diffTabA: WorkbenchTab = tab({
      id: "diff:root-a:src/a.ts",
      kind: "diff",
      title: "a.ts",
      position: 1,
      resource: FILE_A,
    });
    seedWorkbench({
      tabs: [makeChatTab("chat-1"), diffTabA],
      activeTabId: diffTabA.id,
      selectedResource: FILE_A,
      diffs: {
        [diffCacheKey(undefined, FILE_A)]: {
          phase: "ready",
          value: {
            resource: FILE_A,
            binary: false,
            truncated: false,
            hunks: [],
          },
        },
        [diffCacheKey(undefined, FILE_B)]: {
          phase: "ready",
          value: {
            resource: FILE_B,
            binary: false,
            truncated: false,
            hunks: [],
          },
        },
        [diffCacheKey(undefined, FILE_C)]: {
          phase: "ready",
          value: {
            resource: FILE_C,
            binary: false,
            truncated: false,
            hunks: [],
          },
        },
      },
    });

    enterEditorReviewSession({
      projectId: "proj-1",
      chatId: "chat-1",
      scope: "thisTurn",
      files: [{ resource: FILE_A }, { resource: FILE_B }, { resource: FILE_C }],
      activePath: "src/a.ts",
    });

    render(<ActiveEditorCanvas onOpenAgent={onOpenAgent} />);

    await waitFor(() => {
      expect(
        screen.getByRole("region", { name: "Chat diff review navigation" }),
      ).toBeVisible();
    });

    expect(screen.getByText("1 of 3")).toBeVisible();
    expect(
      screen.getByRole("button", { name: "Previous changed file" }),
    ).toBeDisabled();

    fireEvent.click(screen.getByRole("button", { name: "Next changed file" }));
    await waitFor(() => {
      expect(useWorkbenchStore.getState().selectedResource).toEqual(FILE_B);
      expect(screen.getByText("2 of 3")).toBeVisible();
    });

    fireEvent.click(screen.getByRole("button", { name: "Next changed file" }));
    await waitFor(() => {
      expect(useWorkbenchStore.getState().selectedResource).toEqual(FILE_C);
      expect(screen.getByText("3 of 3")).toBeVisible();
    });
    expect(
      screen.getByRole("button", { name: "Next changed file" }),
    ).toBeDisabled();

    fireEvent.click(
      screen.getByRole("button", { name: "Previous changed file" }),
    );
    await waitFor(() => {
      expect(useWorkbenchStore.getState().selectedResource).toEqual(FILE_B);
      expect(screen.getByText("2 of 3")).toBeVisible();
    });

    fireEvent.click(screen.getByRole("button", { name: /Back to Agent/i }));
    expect(useEditorReviewScopeStore.getState().session).toBeNull();
    expect(onOpenAgent).toHaveBeenCalledOnce();
  });

  it("enables inline diff comments in Editor mode and attaches comment chips to originating chat composer", async () => {
    const page = makeChatPage();
    const projection = acpProjectionStoreFor("chat-1");
    projection.setState({
      scope: {
        projectId: "proj-1" as SageProjectId,
        projectGeneration: "1" as ProjectGeneration,
        chatId: "chat-1" as SageChatId,
      },
      page,
    });

    const snapshotTab: WorkbenchTab = tab({
      id: "diff:snapshot:1",
      kind: "diff",
      title: "a.ts",
      position: 1,
      resource: FILE_A,
      diffRef: DIFF_REF_A,
    });
    const cacheKey = diffCacheKey(undefined, FILE_A, DIFF_REF_A);
    seedWorkbench({
      tabs: [
        makeChatTab("chat-1", { title: "Refactor review flow" }),
        snapshotTab,
      ],
      activeTabId: snapshotTab.id,
      diffs: {
        [cacheKey]: {
          phase: "ready",
          value: {
            resource: FILE_A,
            binary: false,
            truncated: false,
            hunks: [
              {
                header: "@@ -1 +1 @@",
                lines: [
                  {
                    kind: "removed",
                    oldLine: 1,
                    newLine: null,
                    text: "const value = oldValue;",
                  },
                  {
                    kind: "added",
                    oldLine: null,
                    newLine: 1,
                    text: "const value = nextValue;",
                  },
                ],
              },
            ],
          },
        },
      },
    });

    enterEditorReviewSession({
      projectId: "proj-1",
      chatId: "chat-1",
      sessionId: "sess-1",
      turnId: "turn-1",
      scope: "thisTurn",
      files: [{ resource: FILE_A, diffRef: DIFF_REF_A }],
      activePath: "src/a.ts",
    });

    render(<ActiveEditorCanvas onOpenAgent={vi.fn()} />);

    const trigger = await screen.findByRole("button", {
      name: "Comment on new line 1",
    });
    fireEvent.click(trigger);

    const input = screen.getByLabelText("Comment on new line 1");
    fireEvent.change(input, { target: { value: "Guard null input here" } });
    fireEvent.click(screen.getByRole("button", { name: "Add to prompt" }));

    await waitFor(() => {
      const attached =
        useWorkbenchStore.getState().chatUiById["chat-1"]?.attachedContext ??
        [];
      expect(attached).toHaveLength(1);
      expect(attached[0]).toMatchObject({
        kind: "diffLineComment",
        side: "new",
        startLine: "1",
        endLine: "1",
        note: "Guard null input here",
      });
    });

    expect(screen.getByLabelText("1 attached comments")).toHaveTextContent("1");
  });

  it("transitions EditorChatPopover across floating, docked, pill, and closed while unmounting ChatSurface in pill and closed", async () => {
    seedWorkbench();
    const intent = useWorkbenchStore.getState().captureChatOwnership("chat-1")!;
    useWorkbenchStore
      .getState()
      .attachChatContext(
        intent,
        diffLineCommentContext(DIFF_REF_A, "new", 1, 1, "Check edge case"),
      );

    enterEditorReviewSession({
      projectId: "proj-1",
      chatId: "chat-1",
      scope: "thisTurn",
      files: [{ resource: FILE_A }, { resource: FILE_B }],
      popoverMode: "floating",
    });

    const { container } = render(<EditorChatPopover />);

    await waitFor(() => {
      expect(
        container.querySelector('[data-popover-mode="floating"]'),
      ).toBeVisible();
      expect(container.querySelector(".chat-surface")).not.toBeNull();
    });

    // Floating -> Docked
    fireEvent.click(screen.getByRole("button", { name: "Dock chat to right" }));
    expect(
      container.querySelector('[data-popover-mode="docked"]'),
    ).toBeVisible();
    expect(container.querySelector(".chat-surface")).not.toBeNull();

    // Docked -> Pill: ChatSurface and transcript MUST unmount completely!
    fireEvent.click(
      screen.getByRole("button", { name: "Minimize chat to pill" }),
    );
    expect(container.querySelector('[data-popover-mode="pill"]')).toBeVisible();
    expect(screen.getByText("Refactor review flow")).toBeVisible();
    expect(screen.getByText(/2 files · 1 comment/)).toBeVisible();
    expect(container.querySelector(".chat-surface")).toBeNull();
    expect(container.querySelector(".message-list")).toBeNull();

    // Pill -> expands back to last expanded mode (docked)
    fireEvent.click(
      screen.getByRole("button", { name: "Expand Refactor review flow" }),
    );
    await waitFor(() => {
      expect(
        container.querySelector('[data-popover-mode="docked"]'),
      ).toBeVisible();
      expect(container.querySelector(".chat-surface")).not.toBeNull();
    });

    // Docked -> Floating -> Escape minimizes back to Pill
    fireEvent.click(screen.getByRole("button", { name: "Float chat card" }));
    const floating = container.querySelector<HTMLElement>(
      '[data-popover-mode="floating"]',
    )!;
    expect(floating).toBeVisible();
    fireEvent.keyDown(floating, { key: "Escape" });
    expect(container.querySelector('[data-popover-mode="pill"]')).toBeVisible();
    expect(container.querySelector(".chat-surface")).toBeNull();

    // Pill -> Closed: renders zero DOM
    fireEvent.click(screen.getByRole("button", { name: "Close chat popover" }));
    expect(container.firstChild).toBeNull();
    expect(container.querySelector(".chat-surface")).toBeNull();
  });

  it("caps review file lists at 300 entries and auto-clears on project switch", () => {
    seedWorkbench();
    const oversized = Array.from({ length: 350 }, (_, index) => ({
      resource: { rootId: "root-a", relativePath: `src/file-${index}.ts` },
    }));
    const session = enterEditorReviewSession({
      projectId: "proj-1",
      chatId: "chat-1",
      files: oversized,
    });
    expect(session?.files).toHaveLength(MAX_EDITOR_REVIEW_FILES);

    const { rerender } = render(<EditorChatPopover />);
    act(() => {
      useWorkbenchStore.setState({
        project: { ...PROJECT, id: "proj-2", name: "Other" },
      });
    });
    rerender(<EditorChatPopover />);
    expect(useEditorReviewScopeStore.getState().session).toBeNull();
  });

  it("portals docked EditorChatPopover into the visible Editor body rather than a sleeping Agent body", async () => {
    seedWorkbench();
    enterEditorReviewSession({
      projectId: "proj-1",
      chatId: "chat-1",
      scope: "thisTurn",
      files: [{ resource: FILE_A }],
      popoverMode: "docked",
    });

    const { container } = render(
      <main className="workbench workbench--editor">
        <div
          className="workbench__body"
          data-testid="sleeping-agent-body"
          style={{ display: "none" }}
        />
        <div
          className="workbench__body"
          data-editor-tools="docked"
          data-testid="visible-editor-body"
        >
          <EditorChatPopover />
        </div>
      </main>,
    );

    await waitFor(() => {
      const sleeping = container.querySelector(
        '[data-testid="sleeping-agent-body"]',
      )!;
      const visible = container.querySelector(
        '[data-testid="visible-editor-body"]',
      )!;
      expect(sleeping.querySelector(".editor-chat-popover--docked")).toBeNull();
      expect(
        visible.querySelector(".editor-chat-popover--docked"),
      ).not.toBeNull();
    });
  });

  it("opens an allGit-only activeResource when entering Editor review from All Git", async () => {
    const openDiff = vi.fn(async () => undefined);
    seedWorkbench({ openDiff });

    await openReviewInEditor({
      projectId: "proj-1",
      chatId: "chat-1",
      scope: "allGit",
      files: [{ resource: FILE_A, inTurn: true }],
      turnFiles: [{ resource: FILE_A, inTurn: true }],
      chatFiles: [{ resource: FILE_A, inTurn: true }],
      activeResource: FILE_UNRELATED,
    });

    expect(openDiff).toHaveBeenCalledWith(FILE_UNRELATED, undefined);
    expect(useEditorReviewScopeStore.getState().session?.activePath).toBe(
      FILE_UNRELATED.relativePath,
    );
  });

  it("resets floating drag offset on dock/undock so resizing never strands the card", async () => {
    seedWorkbench();
    enterEditorReviewSession({
      projectId: "proj-1",
      chatId: "chat-1",
      scope: "thisTurn",
      files: [{ resource: FILE_A }],
      popoverMode: "floating",
    });

    const { container } = render(<EditorChatPopover />);
    const header = container.querySelector<HTMLElement>(
      ".editor-chat-popover__header--draggable",
    )!;
    header.setPointerCapture = vi.fn();

    fireEvent.pointerDown(header, {
      button: 0,
      pointerId: 1,
      clientX: 1200,
      clientY: 600,
    });
    fireEvent.pointerMove(header, {
      pointerId: 1,
      clientX: 700,
      clientY: 450,
    });
    fireEvent.pointerUp(header, { pointerId: 1 });

    const dragged = container.querySelector<HTMLElement>(
      '[data-popover-mode="floating"]',
    )!;
    expect(dragged.style.getPropertyValue("--editor-chat-x")).not.toBe("0px");

    fireEvent.click(screen.getByRole("button", { name: "Dock chat to right" }));
    fireEvent.click(screen.getByRole("button", { name: "Float chat card" }));

    const undocked = container.querySelector<HTMLElement>(
      '[data-popover-mode="floating"]',
    )!;
    expect(undocked.style.getPropertyValue("--editor-chat-x")).toBe("0px");
    expect(undocked.style.getPropertyValue("--editor-chat-y")).toBe("0px");
  });

  it("resizes floating EditorChatPopover from corners and edges within viewport bounds", () => {
    seedWorkbench();
    enterEditorReviewSession({
      projectId: "proj-1",
      chatId: "chat-1",
      scope: "thisTurn",
      files: [{ resource: FILE_A }],
      popoverMode: "floating",
    });

    const { container } = render(<EditorChatPopover />);
    const nw = container.querySelector<HTMLElement>('[data-resize-edge="nw"]')!;
    expect(nw).toBeTruthy();
    expect(
      container.querySelectorAll(".editor-chat-popover__resize"),
    ).toHaveLength(8);
    nw.setPointerCapture = vi.fn();

    fireEvent.pointerDown(nw, {
      button: 0,
      pointerId: 2,
      clientX: 600,
      clientY: 400,
    });
    fireEvent.pointerMove(nw, {
      pointerId: 2,
      clientX: 480,
      clientY: 320,
    });
    fireEvent.pointerUp(nw, { pointerId: 2 });

    const card = container.querySelector<HTMLElement>(
      '[data-popover-mode="floating"]',
    )!;
    expect(card.style.getPropertyValue("--editor-chat-w")).toBe("500px");
    expect(card.style.getPropertyValue("--editor-chat-h")).toBe("560px");

    // Dragging inward past min size clamps to 300x260.
    const wEdge = container.querySelector<HTMLElement>(
      '[data-resize-edge="w"]',
    )!;
    wEdge.setPointerCapture = vi.fn();
    fireEvent.pointerDown(wEdge, {
      button: 0,
      pointerId: 3,
      clientX: 400,
      clientY: 400,
    });
    fireEvent.pointerMove(wEdge, {
      pointerId: 3,
      clientX: 900,
      clientY: 400,
    });
    fireEvent.pointerUp(wEdge, { pointerId: 3 });
    expect(card.style.getPropertyValue("--editor-chat-w")).toBe("300px");
  });

  it("resizes docked EditorChatPopover leftward via drag and keyboard and cleans up CSS var on close", () => {
    seedWorkbench();
    enterEditorReviewSession({
      projectId: "proj-1",
      chatId: "chat-1",
      scope: "thisTurn",
      files: [{ resource: FILE_A }],
      popoverMode: "docked",
    });

    const host = document.createElement("div");
    host.className = "workbench workbench--editor";
    const editorBody = document.createElement("div");
    editorBody.className = "workbench__body";
    editorBody.setAttribute("data-editor-tools", "true");
    host.appendChild(editorBody);
    document.body.appendChild(host);
    try {
      render(<EditorChatPopover />);
      const sep = editorBody.querySelector<HTMLElement>(
        ".editor-chat-popover__dock-resize",
      )!;
      expect(sep).toBeTruthy();
      expect(editorBody.style.getPropertyValue("--editor-chat-docked-w")).toBe(
        "360px",
      );
      expect(
        document.documentElement.style.getPropertyValue(
          "--editor-chat-docked-w",
        ),
      ).toBe("");

      sep.setPointerCapture = vi.fn();
      fireEvent.pointerDown(sep, {
        button: 0,
        pointerId: 4,
        clientX: 900,
        clientY: 400,
      });
      fireEvent.pointerMove(sep, {
        pointerId: 4,
        clientX: 760,
        clientY: 400,
      });
      fireEvent.pointerUp(sep, { pointerId: 4 });
      expect(editorBody.style.getPropertyValue("--editor-chat-docked-w")).toBe(
        "500px",
      );

      fireEvent.keyDown(sep, { key: "ArrowLeft" });
      expect(editorBody.style.getPropertyValue("--editor-chat-docked-w")).toBe(
        "524px",
      );

      fireEvent.click(
        screen.getByRole("button", { name: "Close chat popover" }),
      );
      expect(editorBody.style.getPropertyValue("--editor-chat-docked-w")).toBe(
        "",
      );
    } finally {
      host.remove();
    }
  });

  it("keeps the review bar visible across File, Settings, and zero-file sessions and deduplicates the Chat button in pill mode", async () => {
    const fileTabA: WorkbenchTab = tab({
      id: "file:root-a:src/a.ts",
      title: "a.ts",
      position: 1,
      resource: FILE_A,
    });
    const unrelatedFile: WorkbenchTab = tab({
      id: "file:root-a:src/unrelated.ts",
      title: "unrelated.ts",
      position: 2,
      resource: FILE_UNRELATED,
    });
    seedWorkbench({
      tabs: [
        makeChatTab("chat-1", { title: "Chat: Review auth flow" }),
        fileTabA,
        unrelatedFile,
      ],
      activeTabId: fileTabA.id,
    });

    enterEditorReviewSession({
      projectId: "proj-1",
      chatId: "chat-1",
      scope: "thisTurn",
      files: [{ resource: FILE_A }, { resource: FILE_B }],
      activePath: "src/a.ts",
      popoverMode: "pill",
    });

    render(<ActiveEditorCanvas onOpenAgent={vi.fn()} />);

    await waitFor(() => {
      expect(screen.getByText("Editing reviewed file")).toBeVisible();
      expect(screen.getByText("1 of 2")).toBeVisible();
    });
    // Pill mode hides the review bar's duplicate Chat toggle.
    expect(
      screen.queryByRole("button", { name: "Toggle Agent chat popover" }),
    ).toBeNull();

    // Unrelated file tab shows Chat review active with count, never faking 1 of 2.
    act(() => {
      useWorkbenchStore.setState({ activeTabId: unrelatedFile.id });
    });
    expect(screen.getByText("Chat review active")).toBeVisible();
    expect(screen.getByText("2 files")).toBeVisible();

    // Closed popover exposes recoverable Show Chat button on every tab.
    act(() => {
      useEditorReviewScopeStore.getState().setPopoverMode("closed");
    });
    expect(
      screen.getByRole("button", { name: "Toggle Agent chat popover" }),
    ).toHaveTextContent("Show Chat");

    // Zero-file session shows "From chat: <title>", no "0 files", and hides stepper.
    act(() => {
      enterEditorReviewSession({
        projectId: "proj-1",
        chatId: "chat-1",
        scope: "thisTurn",
        files: [],
        popoverMode: "closed",
      });
    });
    expect(screen.getByText("From chat: Review auth flow")).toBeVisible();
    expect(screen.queryByText(/0 files/i)).toBeNull();
    expect(
      screen.queryByRole("group", { name: "Step through reviewed files" }),
    ).toBeNull();
  });

  it("reports EditorChatPopover's chatId as visible to native notification visibility while open and clears it in pill/closed modes", async () => {
    const reports: Array<{
      generation: number;
      revision: number;
      documentVisible: boolean;
      chatIds: string[];
    }> = [];
    let gen = 0;
    const prevInternals = Reflect.get(window, "__TAURI_INTERNALS__");
    const prevEventInternals = Reflect.get(
      window,
      "__TAURI_EVENT_PLUGIN_INTERNALS__",
    );
    Reflect.set(window, "__TAURI_EVENT_PLUGIN_INTERNALS__", {
      unregisterListener: () => undefined,
    });
    Reflect.set(window, "__TAURI_INTERNALS__", {
      invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === "begin_notification_visibility") return ++gen;
        if (cmd === "report_notification_visibility") {
          reports.push((args as { update: (typeof reports)[number] }).update);
          return undefined;
        }
        return null;
      }),
      transformCallback: () => 0,
      unregisterCallback: () => undefined,
    });
    try {
      seedWorkbench();
      act(() => {
        enterEditorReviewSession({
          projectId: "proj-1",
          chatId: "chat-1",
          scope: "thisTurn",
          files: [],
          popoverMode: "floating",
        });
      });

      const view = render(<EditorChatPopover />);
      await waitFor(() =>
        expect(reports.at(-1)).toMatchObject({
          documentVisible: true,
          chatIds: ["chat-1"],
        }),
      );

      act(() => {
        useEditorReviewScopeStore.getState().setPopoverMode("pill");
      });
      await waitFor(() =>
        expect(reports.at(-1)).toMatchObject({
          documentVisible: false,
          chatIds: [],
        }),
      );

      act(() => {
        useEditorReviewScopeStore.getState().setPopoverMode("docked");
      });
      await waitFor(() =>
        expect(reports.at(-1)).toMatchObject({
          documentVisible: true,
          chatIds: ["chat-1"],
        }),
      );

      view.unmount();
      await waitFor(() =>
        expect(reports.at(-1)).toMatchObject({
          documentVisible: false,
          chatIds: [],
        }),
      );
    } finally {
      if (prevInternals === undefined)
        Reflect.deleteProperty(window, "__TAURI_INTERNALS__");
      else Reflect.set(window, "__TAURI_INTERNALS__", prevInternals);
      if (prevEventInternals === undefined)
        Reflect.deleteProperty(window, "__TAURI_EVENT_PLUGIN_INTERNALS__");
      else
        Reflect.set(
          window,
          "__TAURI_EVENT_PLUGIN_INTERNALS__",
          prevEventInternals,
        );
    }
  });

  it("portals a docked EditorChatPopover into the Editor body rather than a preceding hidden Agent body", () => {
    seedWorkbench();
    act(() => {
      enterEditorReviewSession({
        projectId: "proj-1",
        chatId: "chat-1",
        scope: "thisTurn",
        files: [],
        popoverMode: "docked",
      });
    });

    const view = render(
      <div className="workbench workbench--editor">
        <div
          className="workbench__body"
          data-testid="agent-body"
          style={{ display: "none" }}
        />
        <div
          className="workbench__body"
          data-editor-tools="true"
          data-testid="editor-body"
        >
          <EditorChatPopover />
        </div>
      </div>,
    );

    const agentBody = view.getByTestId("agent-body");
    const editorBody = view.getByTestId("editor-body");
    const dockedPopover = editorBody.querySelector(
      ".editor-chat-popover--docked",
    );
    expect(agentBody.querySelector(".editor-chat-popover--docked")).toBeNull();
    expect(dockedPopover).not.toBeNull();
    expect(dockedPopover).toBeVisible();

    // Toggling docked -> floating -> docked keeps the same popover body mounted.
    const chatBody = dockedPopover!.querySelector(".editor-chat-popover__body");
    expect(chatBody).not.toBeNull();
    act(() => {
      useEditorReviewScopeStore.getState().setPopoverMode("floating");
    });
    expect(editorBody.querySelector(".editor-chat-popover__body")).toBe(
      chatBody,
    );
    act(() => {
      useEditorReviewScopeStore.getState().setPopoverMode("docked");
    });
    expect(editorBody.querySelector(".editor-chat-popover__body")).toBe(
      chatBody,
    );
  });

  it("auto-collapses sidebarOpen when docking at <= 960px and leaves it open above 960px", () => {
    const prevWidth = window.innerWidth;
    const setWidth = (width: number) => {
      Object.defineProperty(window, "innerWidth", {
        configurable: true,
        writable: true,
        value: width,
      });
    };
    try {
      seedWorkbench({ sidebarOpen: true });
      setWidth(820);
      enterEditorReviewSession({
        projectId: "proj-1",
        chatId: "chat-1",
        scope: "thisTurn",
        files: [{ resource: FILE_A }],
        popoverMode: "floating",
      });
      const { unmount } = render(<EditorChatPopover />);
      fireEvent.click(
        screen.getByRole("button", { name: "Dock chat to right" }),
      );
      expect(useWorkbenchStore.getState().sidebarOpen).toBe(false);

      // Re-open sidebar, minimize to pill, and dock from pill at 960px.
      act(() => {
        useWorkbenchStore.setState({ sidebarOpen: true });
        useEditorReviewScopeStore.getState().setPopoverMode("pill");
      });
      setWidth(960);
      fireEvent.click(
        screen.getByRole("button", { name: "Dock chat to right" }),
      );
      expect(useWorkbenchStore.getState().sidebarOpen).toBe(false);
      unmount();

      // Above 960px, docking leaves sidebarOpen untouched.
      seedWorkbench({ sidebarOpen: true });
      setWidth(1280);
      enterEditorReviewSession({
        projectId: "proj-1",
        chatId: "chat-1",
        scope: "thisTurn",
        files: [{ resource: FILE_A }],
        popoverMode: "floating",
      });
      render(<EditorChatPopover />);
      fireEvent.click(
        screen.getByRole("button", { name: "Dock chat to right" }),
      );
      expect(useWorkbenchStore.getState().sidebarOpen).toBe(true);
    } finally {
      setWidth(prevWidth);
    }
  });
});
