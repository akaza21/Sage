import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  acpProjectionStoreFor,
  clearAcpProjectionRegistry,
} from "../../app/acpProjectionRegistry";
import {
  seedSnapshotOwner,
  snapshotPage,
  snapshotRef,
} from "../../app/agentDiff.fixture";
import { useWorkbenchStore } from "../../app/store";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";
import { acpDesktop } from "../../services/acpDesktop";
import { useAgentChangesState } from "../../workbench/agentChangesState";
import {
  OPEN_REVIEW_IN_EDITOR_EVENT,
  type OpenReviewInEditorPayload,
} from "./agentChanges";
import { ChangesSurface } from "./ChangesSurface";

const initial = useWorkbenchStore.getState();

function openScopeMenu() {
  fireEvent.click(screen.getByRole("button", { name: /^Changes scope:/ }));
  return screen.getByRole("menu", { name: "Changes scope" });
}

function openViewOptionsMenu() {
  fireEvent.click(screen.getByRole("button", { name: "View options" }));
  return screen.getByRole("menu", { name: "Changes view options" });
}

beforeEach(() => {
  clearAcpProjectionRegistry();
  seedSnapshotOwner();
  vi.spyOn(acpDesktop, "getFileSnapshot").mockResolvedValue({
    ...snapshotRef,
    projectionRevision: "1" as never,
    oldText: "const a = 1;\n",
    newText: "const a = 2;\n",
    oldBytes: 13,
    newBytes: 13,
  });
  vi.spyOn(getWorkbenchPorts().repository, "getFileDiff").mockImplementation(
    async (resource) => ({
      resource,
      binary: false,
      truncated: false,
      hunks: [
        {
          header: "@@ -1 +1 @@",
          lines: [
            { kind: "removed", oldLine: 1, newLine: null, text: "old line" },
            {
              kind: "added",
              oldLine: null,
              newLine: 1,
              text: `new ${resource.relativePath}`,
            },
          ],
        },
      ],
    }),
  );
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  clearAcpProjectionRegistry();
  useAgentChangesState.getState().close();
  useWorkbenchStore.setState(initial, true);
});

it("renders 1-row scope dropdown, stepper, and View options popover for Unified/Split and Single/Stacked", async () => {
  const page = snapshotPage();
  render(<ChangesSurface page={page} chatId={page.chatId} />);

  expect(
    screen.getByRole("button", { name: "Changes scope: This turn (1)" }),
  ).toBeVisible();
  expect(
    await screen.findByRole("table", { name: "Unified file diff" }),
  ).toBeVisible();
  expect(screen.getByText("Saved turn snapshot")).toBeVisible();
  expect(screen.getByText("1/1")).toBeVisible();

  const opts1 = openViewOptionsMenu();
  fireEvent.click(within(opts1).getByRole("menuitemradio", { name: "Split" }));
  expect(
    await screen.findByRole("table", { name: "Split file diff" }),
  ).toBeVisible();

  const opts2 = openViewOptionsMenu();
  fireEvent.click(
    within(opts2).getByRole("menuitemradio", { name: "Stacked list" }),
  );
  expect(
    screen.getByRole("feed", { name: "Stacked file diffs" }),
  ).toBeVisible();
});

it("navigates multiple Git files with file rail keyboard nav, Prev/Next stepper, and empty-scope fallback CTA", async () => {
  useWorkbenchStore.setState({
    repositories: {
      roots: [
        {
          rootId: "root-a",
          state: "repository",
          branch: "main",
          elapsedMs: 0,
          truncated: false,
          message: null,
          changes: ["one.ts", "two.ts"].map((path) => ({
            resource: { rootId: "root-a", relativePath: path },
            indexStatus: "unchanged",
            worktreeStatus: "modified",
            additions: 1,
            deletions: 0,
          })),
        },
      ],
      truncated: false,
      elapsedMs: 0,
    },
  });

  render(<ChangesSurface page={null} />);
  // Empty This turn offers 1-click fallback CTA to All Git (2) and hides stepper.
  expect(screen.queryByRole("group", { name: "File navigation" })).toBeNull();
  expect(screen.getByRole("button", { name: "Open in Editor" })).toBeDisabled();
  fireEvent.click(screen.getByRole("button", { name: "View All Git (2)" }));

  expect(await screen.findByText("+new one.ts")).toBeVisible();
  expect(screen.getByText("1/2")).toBeVisible();
  expect(screen.getAllByRole("table")).toHaveLength(1);

  // Scope attribution note lives inside View options footer.
  const opts = openViewOptionsMenu();
  expect(within(opts).getByText(/not attributed to this chat/)).toBeVisible();
  fireEvent.keyDown(opts, { key: "Escape" });

  fireEvent.click(screen.getByRole("button", { name: "Next changed file" }));
  expect(await screen.findByText("+new two.ts")).toBeVisible();
  expect(screen.getByText("2/2")).toBeVisible();

  // Keyboard navigation in file rail
  const twoOption = screen.getByRole("button", { name: /two\.ts/ });
  fireEvent.keyDown(twoOption, { key: "ArrowUp" });
  expect(await screen.findByText("+new one.ts")).toBeVisible();
  expect(screen.getByText("1/2")).toBeVisible();

  const scopeMenu = openScopeMenu();
  fireEvent.click(
    within(scopeMenu).getByRole("menuitemradio", { name: /All Git · Staged/ }),
  );
  expect(screen.getByText("No changes in this scope.")).toBeVisible();
});

it("disables All Git scope items when Git is unavailable", () => {
  useWorkbenchStore.setState({
    repositories: { roots: [], elapsedMs: 0, truncated: false },
  });
  render(<ChangesSurface page={null} />);
  const scopeMenu = openScopeMenu();
  expect(
    within(scopeMenu).getByRole("menuitemradio", {
      name: /All Git · Unstaged/,
    }),
  ).toBeDisabled();
  expect(
    within(scopeMenu).getByRole("menuitemradio", { name: /All Git · Staged/ }),
  ).toBeDisabled();
});

it("attaches inline diff line comment chips in both Unified and Split modes", async () => {
  const page = snapshotPage();
  useWorkbenchStore.setState({
    tabs: [
      {
        id: page.chatId,
        kind: "chat",
        title: "Chat",
        position: 0,
        pinned: true,
        dirty: false,
      },
    ],
    activeTabId: page.chatId,
    chatOwnershipEpoch: 1,
    chatUiById: {
      [page.chatId]: {
        composerText: "",
        attachedContext: [],
        sending: false,
        error: null,
        errorKind: null,
        requestGeneration: 0,
      },
    },
  });

  render(<ChangesSurface page={page} chatId={page.chatId} />);
  expect(
    await screen.findByRole("table", { name: "Unified file diff" }),
  ).toBeVisible();

  // Unified inline comment
  fireEvent.click(
    screen.getByRole("button", { name: "Comment on new line 1" }),
  );
  const input = screen.getByLabelText("Comment on new line 1");
  fireEvent.change(input, { target: { value: "Rename this variable" } });
  fireEvent.click(screen.getByRole("button", { name: "Add to prompt" }));

  const attached =
    useWorkbenchStore.getState().chatUiById[page.chatId]?.attachedContext ?? [];
  expect(attached).toHaveLength(1);
  expect(attached[0]).toMatchObject({
    kind: "diffLineComment",
    side: "new",
    startLine: "1",
    note: "Rename this variable",
  });

  // Switch to Split via View options and comment on old line 1
  const opts = openViewOptionsMenu();
  fireEvent.click(within(opts).getByRole("menuitemradio", { name: "Split" }));
  expect(
    await screen.findByRole("table", { name: "Split file diff" }),
  ).toBeVisible();
  fireEvent.click(
    screen.getByRole("button", { name: "Comment on old line 1" }),
  );
  const oldInput = screen.getByLabelText("Comment on old line 1");
  fireEvent.change(oldInput, { target: { value: "Keep old fallback" } });
  fireEvent.click(screen.getByRole("button", { name: "Add to prompt" }));

  const attachedAfter =
    useWorkbenchStore.getState().chatUiById[page.chatId]?.attachedContext ?? [];
  expect(attachedAfter).toHaveLength(2);
  expect(attachedAfter[1]).toMatchObject({
    kind: "diffLineComment",
    side: "old",
    startLine: "1",
    note: "Keep old fallback",
  });
});

it("attaches a working-tree file/line reference for shell-edit diffs without diffRef", async () => {
  const page = snapshotPage();
  useWorkbenchStore.setState({
    tabs: [
      {
        id: page.chatId,
        kind: "chat",
        title: "Chat",
        position: 0,
        pinned: true,
        dirty: false,
      },
    ],
    activeTabId: page.chatId,
    chatOwnershipEpoch: 1,
    chatUiById: {
      [page.chatId]: {
        composerText: "",
        attachedContext: [],
        sending: false,
        error: null,
        errorKind: null,
        requestGeneration: 0,
      },
    },
    repositories: {
      roots: [
        {
          rootId: "root-a",
          state: "repository",
          branch: "main",
          elapsedMs: 0,
          truncated: false,
          message: null,
          changes: [
            {
              resource: { rootId: "root-a", relativePath: "src/shell.ts" },
              indexStatus: "unchanged",
              worktreeStatus: "modified",
              additions: 1,
              deletions: 1,
            },
          ],
        },
      ],
      truncated: false,
      elapsedMs: 0,
    },
  });

  render(<ChangesSurface page={page} chatId={page.chatId} />);
  const scopeMenu = openScopeMenu();
  fireEvent.click(
    within(scopeMenu).getByRole("menuitemradio", {
      name: /All Git · Unstaged/,
    }),
  );
  expect(await screen.findByText("+new src/shell.ts")).toBeVisible();

  fireEvent.click(
    screen.getByRole("button", { name: "Comment on new line 1" }),
  );
  const input = screen.getByLabelText("Comment on new line 1");
  fireEvent.change(input, { target: { value: "Check shell script output" } });
  fireEvent.click(screen.getByRole("button", { name: "Add to prompt" }));

  expect(
    useWorkbenchStore.getState().chatUiById[page.chatId]?.composerText,
  ).toContain("`src/shell.ts:1` (line): Check shell script output");
});

it("emits Open in Editor review payload with turnFiles and chatFiles", async () => {
  const page = snapshotPage();
  const captured: OpenReviewInEditorPayload[] = [];
  const handler = (event: Event) => {
    event.preventDefault();
    captured.push((event as CustomEvent<OpenReviewInEditorPayload>).detail);
  };
  window.addEventListener(OPEN_REVIEW_IN_EDITOR_EVENT, handler);
  try {
    render(<ChangesSurface page={page} chatId={page.chatId} />);
    await screen.findByRole("table", { name: "Unified file diff" });
    fireEvent.click(screen.getByRole("button", { name: "Open in Editor" }));
    expect(captured).toHaveLength(1);
    expect(captured[0]).toMatchObject({
      projectId: page.projectId,
      chatId: page.chatId,
      scope: "thisTurn",
      activePath: "src/a.ts",
    });
    expect(captured[0].files).toHaveLength(1);
    expect(captured[0].turnFiles).toHaveLength(1);
    expect(captured[0].chatFiles).toHaveLength(1);
  } finally {
    window.removeEventListener(OPEN_REVIEW_IN_EDITOR_EVENT, handler);
  }
});

it("holds a snapshot without rescanning streamed pages until explicit refresh", async () => {
  const page = snapshotPage();
  const view = render(<ChangesSurface page={page} chatId={page.chatId} />);
  expect(
    await screen.findByRole("table", { name: "Unified file diff" }),
  ).toBeVisible();
  const next = {
    ...page,
    turns: [
      ...page.turns,
      { ...page.turns[0], id: "new-turn" as never, ordinal: 2, items: [] },
    ],
  };
  view.rerender(<ChangesSurface page={next} chatId={page.chatId} />);
  expect(
    screen.getByRole("table", { name: "Unified file diff" }),
  ).toBeVisible();
  const opts = openViewOptionsMenu();
  fireEvent.click(
    within(opts).getByRole("menuitem", { name: "Refresh changes" }),
  );
  expect(screen.queryByRole("table")).toBeNull();
  expect(screen.getByText("No changes in this scope.")).toBeVisible();
  expect(
    screen.getByRole("button", { name: "View This chat (1)" }),
  ).toBeVisible();
});

it("shows complete totals in View options footer and hides them for unknown or partial counts", async () => {
  const page = snapshotPage();
  const item = page.turns[0].items[0];
  if (item.kind !== "fileChangeDiff") throw new Error("Missing edit fixture");
  const first = { ...item.payload.changes[0], additions: 1, deletions: 2 };
  const second = {
    ...first,
    resource: {
      kind: "resource" as const,
      resource: { rootId: "root-a", relativePath: "src/b.ts" },
    },
    additions: 3,
    deletions: 5,
  };
  const withChanges = (
    changes: typeof item.payload.changes,
    truncated = false,
  ) => ({
    ...page,
    turns: [
      {
        ...page.turns[0],
        items: changes.map((change, index) => ({
          ...item,
          id: `${item.id}-${index}` as typeof item.id,
          ordinal: index + 1,
          payload: { ...item.payload, changes: [change], truncated },
        })),
      },
    ],
  });
  const view = render(
    <ChangesSurface page={withChanges([first, second])} chatId={page.chatId} />,
  );
  const opts1 = openViewOptionsMenu();
  expect(within(opts1).getByLabelText("Total line changes")).toHaveTextContent(
    "+4−7",
  );
  fireEvent.keyDown(window, { key: "Escape" });

  view.rerender(
    <ChangesSurface
      page={withChanges([first, { ...second, additions: null }])}
      chatId={page.chatId}
    />,
  );
  await act(async () => {
    const opts = openViewOptionsMenu();
    fireEvent.click(
      within(opts).getByRole("menuitem", { name: "Refresh changes" }),
    );
  });
  const opts2 = openViewOptionsMenu();
  expect(within(opts2).queryByLabelText("Total line changes")).toBeNull();
  fireEvent.keyDown(window, { key: "Escape" });

  view.rerender(
    <ChangesSurface
      page={withChanges([first, second], true)}
      chatId={page.chatId}
    />,
  );
  await act(async () => {
    const opts = openViewOptionsMenu();
    fireEvent.click(
      within(opts).getByRole("menuitem", { name: "Refresh changes" }),
    );
  });
  const opts3 = openViewOptionsMenu();
  expect(within(opts3).queryByLabelText("Total line changes")).toBeNull();
});

it("subscribes live to the chat projection store so This turn and This chat match the turn card as edits land", async () => {
  const page = snapshotPage();
  const chatId = "chat-live-sync";
  const emptyPage = { ...page, chatId: chatId as never, turns: [] };
  const store = acpProjectionStoreFor(chatId);
  const scope = {
    projectId: page.projectId,
    chatId: chatId as never,
    projectGeneration: "1" as never,
  };
  store.getState().activateScope(scope);
  store.getState().applyAuthoritativePage(scope, emptyPage);

  // Mount ChangesSurface before the turn finishes (mirrors right-pane Changes).
  render(<ChangesSurface chatId={chatId} />);
  expect(
    screen.getByRole("button", { name: "Changes scope: This turn (0)" }),
  ).toBeVisible();

  // When the turn lands in the projection store, ChangesSurface updates live.
  act(() => {
    store.getState().applyAuthoritativePage(scope, {
      ...page,
      chatId: chatId as never,
      projectionRevision: "2" as never,
      turns: [
        {
          ...page.turns[0],
          items: page.turns[0].items.map((item) => ({
            ...item,
            chatId: chatId as never,
          })),
        },
      ],
    });
  });

  expect(
    await screen.findByRole("button", {
      name: "Changes scope: This turn (1)",
    }),
  ).toBeVisible();
  const menu = openScopeMenu();
  expect(
    within(menu).getByRole("menuitemradio", { name: /This chat.*1/ }),
  ).toBeVisible();
});
