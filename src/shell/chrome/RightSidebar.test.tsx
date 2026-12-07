import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useWorkbenchStore } from "../../app/store";
import type { RootRepositoryStatus } from "../../domain/repository";
import { workspaceSearchDesktop } from "../../features/search/api/workspaceSearchDesktop";
import { RightSidebar } from "./RightSidebar";
const initialState = useWorkbenchStore.getState();

afterEach(() => {
  useWorkbenchStore.setState(initialState, true);
  Reflect.deleteProperty(Element.prototype, "scrollIntoView");
});

describe("RightSidebar beta tool rail", () => {
  it("exposes only backed Project tools", () => {
    useWorkbenchStore.setState({ sidebarOpen: false });

    render(<RightSidebar compact={false} />);

    expect(
      screen.getByRole("button", { name: "Explorer" }),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Search" })).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Source Control" }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Preview" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Problems" })).toBeNull();
    expect(screen.getByRole("button", { name: "Outline" })).toBeInTheDocument();
  });

  it("hides and reshows the docked side bar from the shown view's item", () => {
    useWorkbenchStore.setState({ sidebarOpen: true, sidebarView: "search" });
    render(<RightSidebar compact={false} />);
    const search = screen.getByRole("button", { name: "Search" });

    fireEvent.click(search);
    expect(screen.queryByLabelText("Search project tools")).toBeNull();
    expect(search).toHaveAttribute("aria-pressed", "false");
    expect(search).not.toHaveAttribute("aria-expanded");

    fireEvent.click(search);
    expect(screen.getByLabelText("Search project tools")).toBeInTheDocument();
    expect(search).toHaveAttribute("aria-pressed", "true");

    fireEvent.click(screen.getByRole("button", { name: "Outline" }));
    expect(screen.getByLabelText("Outline project tools")).toBeInTheDocument();
  });

  it("counts pending changes across roots and nested repositories", () => {
    const root = (rootId: string, paths: string[]): RootRepositoryStatus => ({
      rootId,
      state: "repository",
      branch: "main",
      changes: paths.map((relativePath) => ({
        resource: { rootId, relativePath },
        indexStatus: "unchanged",
        worktreeStatus: "modified",
        additions: 1,
        deletions: 0,
      })),
      truncated: false,
      changesOverflowed: false,
      elapsedMs: 1,
      message: null,
    });
    const repositories = (roots: RootRepositoryStatus[]) => ({
      repositories: { roots, truncated: false, elapsedMs: 1 },
    });
    useWorkbenchStore.setState(
      repositories([root("a", ["one.ts", "two.ts"]), root("b", ["three.ts"])]),
    );
    const { container } = render(<RightSidebar compact={false} />);
    const scm = screen.getByRole("button", {
      name: "Source Control (3 pending)",
    });
    expect(scm).toHaveTextContent("3");

    act(() =>
      useWorkbenchStore.setState({
        ...repositories([root("a", [])]),
        repositorySummaries: [
          {
            ref: { rootId: "a", relativePath: "api" },
            state: "repository",
            branch: "main",
            changeCount: 4,
            changesOverflowed: false,
            message: null,
          },
        ],
      }),
    );
    expect(scm).toHaveTextContent("4");

    act(() =>
      useWorkbenchStore.setState({
        ...repositories([root("a", [])]),
        repositorySummaries: [],
      }),
    );
    expect(container.querySelector(".activity-rail__badge")).toBeNull();
  });

  it("opens the Editor Settings tab from the activity bar's foot", async () => {
    render(<RightSidebar compact={false} />);
    expect(screen.getByRole("toolbar", { name: "Activity" })).toHaveAttribute(
      "aria-orientation",
      "vertical",
    );

    fireEvent.click(screen.getByRole("button", { name: "Settings" }));

    await vi.waitFor(() => {
      const state = useWorkbenchStore.getState();
      expect(state.activeTabId).toBe("settings:appearance");
      expect(
        state.tabs.filter((tab) => tab.kind === "settings").map((t) => t.id),
      ).toEqual(["settings:appearance"]);
    });
  });
});

describe("RightSidebar Search", () => {
  it("searches the active Project and opens a result through the workbench", async () => {
    const openFileLocation = vi.fn(async () => undefined);
    const search = vi
      .spyOn(workspaceSearchDesktop, "search")
      .mockResolvedValue({
        requestId: "request-a",
        projectId: "project-a",
        transitionEpoch: 7,
        indexGeneration: 0,
        query: "needle",
        matches: [
          {
            resource: { rootId: "root-a", relativePath: "src/main.ts" },
            lineNumber: 9,
            columnNumber: 3,
            preview: "const needle = true;",
          },
        ],
        roots: [
          {
            rootId: "root-a",
            rootName: "Root",
            state: "complete",
            filesScanned: 1,
            bytesScanned: 20,
            entriesVisited: 1,
            skippedFiles: 0,
            errorCount: 0,
            message: null,
          },
        ],
        truncated: false,
        continuationToken: null,
        limitReasons: [],
        elapsedMs: 1,
      });
    useWorkbenchStore.setState({
      sidebarOpen: true,
      sidebarView: "search",
      project: {
        id: "project-a",
        name: "A",
        roots: [
          {
            id: "root-a",
            name: "Root",
            ordinal: 0,
            availability: "available",
            message: null,
          },
        ],
      },
      nativeTransitionEpoch: 7,
      openFileLocation,
    });

    render(<RightSidebar compact={false} />);
    const query = await screen.findByLabelText("Search text");
    const form = query.closest("form");
    expect(form).not.toBeNull();
    fireEvent.change(query, {
      target: { value: "needle" },
    });
    fireEvent.submit(form!);

    const result = await screen.findByRole("button", {
      name: "Open src/main.ts at line 9, column 3",
    });
    expect(search).toHaveBeenCalledWith(
      {
        projectId: "project-a",
        expectedTransitionEpoch: 7,
        indexGeneration: 0,
        continuationToken: null,
        query: "needle",
        caseSensitive: false,
        wholeWord: false,
        includePatterns: [],
        excludePatterns: [],
      },
      expect.any(AbortSignal),
    );

    fireEvent.click(result);
    expect(openFileLocation).toHaveBeenCalledWith({
      projectId: "project-a",
      transitionEpoch: 7,
      resource: { rootId: "root-a", relativePath: "src/main.ts" },
      lineNumber: 9,
      columnNumber: 3,
      selection: {
        kind: "match",
        query: "needle",
        caseSensitive: false,
      },
    });
  });
});

describe("RightSidebar Source Control mutations", () => {
  it("commits staged changes per root and keeps root-scoped failures in Source Control", async () => {
    const commitRepository = vi
      .fn<(rootId: string, message: string) => Promise<boolean>>()
      .mockResolvedValueOnce(true)
      .mockResolvedValueOnce(false);
    useWorkbenchStore.setState({
      sidebarOpen: true,
      sidebarView: "sourceControl",
      project: {
        id: "project-a",
        name: "A",
        roots: [
          {
            id: "root-a",
            name: "Alpha",
            ordinal: 0,
            availability: "available",
            message: null,
          },
          {
            id: "root-b",
            name: "Beta",
            ordinal: 1,
            availability: "available",
            message: null,
          },
        ],
      },
      repositories: {
        roots: [
          {
            rootId: "root-a",
            state: "repository",
            branch: "main",
            changes: [
              {
                resource: { rootId: "root-a", relativePath: "staged.txt" },
                indexStatus: "modified",
                worktreeStatus: "unchanged",
                additions: 1,
                deletions: 0,
              },
            ],
            truncated: false,
            elapsedMs: 1,
            message: null,
          },
          {
            rootId: "root-b",
            state: "repository",
            branch: "main",
            changes: [],
            truncated: false,
            elapsedMs: 1,
            message: null,
          },
        ],
        truncated: false,
        elapsedMs: 2,
      },
      commitRepository,
    });

    render(<RightSidebar compact={false} />);
    const alphaMessage = await screen.findByRole("textbox", {
      name: "Commit message for Alpha",
    });
    const alphaCommit = screen.getByRole("button", {
      name: "Commit staged changes in Alpha",
    });
    expect(alphaCommit).toBeDisabled();
    expect(
      screen.getByRole("button", {
        name: "Commit staged changes in Beta",
      }),
    ).toBeDisabled();

    fireEvent.change(alphaMessage, { target: { value: "é".repeat(4_096) } });
    expect(alphaCommit).toBeEnabled();
    fireEvent.change(alphaMessage, { target: { value: "é".repeat(4_097) } });
    expect(alphaCommit).toBeDisabled();
    expect(alphaMessage).toHaveAttribute("aria-invalid", "true");
    expect(
      screen.getByRole("alert", { name: "Alpha commit message invalid" }),
    ).toHaveTextContent("8192 UTF-8 bytes or fewer");

    fireEvent.change(alphaMessage, { target: { value: "  Root A only  " } });
    fireEvent.keyDown(alphaMessage, { key: "Enter", ctrlKey: true });
    await vi.waitFor(() =>
      expect(commitRepository).toHaveBeenCalledWith(
        "root-a",
        "  Root A only  ",
      ),
    );
    await vi.waitFor(() => expect(alphaMessage).toHaveValue(""));
    await vi.waitFor(() => expect(alphaMessage).toHaveFocus());

    fireEvent.change(alphaMessage, { target: { value: "Retry me" } });
    fireEvent.submit(alphaMessage.closest("form")!);
    await vi.waitFor(() => expect(commitRepository).toHaveBeenCalledTimes(2));
    act(() => {
      useWorkbenchStore.setState({
        repositoryCommitError: {
          rootId: "root-a",
          kind: "failed",
          message: "Local Git identity is missing",
        },
      });
    });
    expect(
      screen.getByRole("alert", { name: "Alpha commit failed" }),
    ).toHaveTextContent("Local Git identity is missing");
    expect(alphaMessage).toHaveValue("Retry me");
    expect(alphaMessage).toHaveFocus();
    expect(useWorkbenchStore.getState().error).toBeNull();
  });

  it("disambiguates duplicate root names in every commit control", () => {
    useWorkbenchStore.setState({
      sidebarOpen: true,
      sidebarView: "sourceControl",
      project: {
        id: "project-a",
        name: "A",
        roots: [
          {
            id: "root-a",
            name: "Shared",
            ordinal: 0,
            availability: "available",
            message: null,
          },
          {
            id: "root-b",
            name: "Shared",
            ordinal: 1,
            availability: "available",
            message: null,
          },
        ],
      },
      repositories: {
        roots: [
          {
            rootId: "root-a",
            state: "repository",
            branch: "main",
            changes: [],
            truncated: false,
            elapsedMs: 1,
            message: null,
          },
          {
            rootId: "root-b",
            state: "repository",
            branch: "main",
            changes: [],
            truncated: false,
            elapsedMs: 1,
            message: null,
          },
        ],
        truncated: false,
        elapsedMs: 2,
      },
    });

    render(<RightSidebar compact={false} />);

    expect(
      screen.getByRole("textbox", {
        name: "Commit message for Shared (root 1)",
      }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("textbox", {
        name: "Commit message for Shared (root 2)",
      }),
    ).toBeInTheDocument();
    expect(screen.getByText("Shared (root 1)")).toBeInTheDocument();
    expect(screen.getByText("Shared (root 2)")).toBeInTheDocument();
  });

  it("keeps the retained draft focusable after an effect-unknown projection", async () => {
    const root: RootRepositoryStatus = {
      rootId: "root-a",
      state: "repository",
      branch: "main",
      changes: [
        {
          resource: { rootId: "root-a", relativePath: "staged.txt" },
          indexStatus: "modified",
          worktreeStatus: "unchanged",
          additions: 1,
          deletions: 0,
        },
      ],
      truncated: false,
      elapsedMs: 1,
      message: null,
    };
    const commitRepository = vi.fn(async () => {
      useWorkbenchStore.setState({
        repositories: {
          roots: [
            {
              ...root,
              changes: [],
              truncated: true,
              message:
                "Commit outcome is uncertain. Refresh Source Control to reconcile.",
            },
          ],
          truncated: true,
          elapsedMs: 2,
        },
        repositoryCommitError: {
          rootId: "root-a",
          kind: "effectUnknown",
          message: "Commit outcome is uncertain",
        },
      });
      return false;
    });
    useWorkbenchStore.setState({
      sidebarOpen: true,
      sidebarView: "sourceControl",
      project: {
        id: "project-a",
        name: "A",
        roots: [
          {
            id: "root-a",
            name: "Alpha",
            ordinal: 0,
            availability: "available",
            message: null,
          },
        ],
      },
      repositories: { roots: [root], truncated: false, elapsedMs: 1 },
      commitRepository,
    });

    render(<RightSidebar compact={false} />);
    const message = screen.getByRole("textbox", {
      name: "Commit message for Alpha",
    });
    fireEvent.change(message, { target: { value: "Retain this draft" } });
    fireEvent.submit(message.closest("form")!);

    await vi.waitFor(() => expect(commitRepository).toHaveBeenCalledOnce());
    await vi.waitFor(() => expect(message).toHaveFocus());
    expect(message).toBeEnabled();
    expect(message).toHaveValue("Retain this draft");
    fireEvent.change(message, { target: { value: "Edit retained draft" } });
    expect(message).toHaveValue("Edit retained draft");
    expect(
      screen.getByRole("alert", { name: "Alpha commit failed" }),
    ).toHaveTextContent("Commit outcome is uncertain");
    expect(
      screen.getByRole("button", { name: "Commit staged changes in Alpha" }),
    ).toBeDisabled();
  });

  it("stages and unstages exact root-qualified changes with accessible actions", () => {
    const mutateRepositoryFile = vi.fn(async () => true);
    useWorkbenchStore.setState({
      sidebarOpen: true,
      sidebarView: "sourceControl",
      project: {
        id: "project-a",
        name: "A",
        roots: [
          {
            id: "root-a",
            name: "Alpha",
            ordinal: 0,
            availability: "available",
            message: null,
          },
          {
            id: "root-b",
            name: "Beta",
            ordinal: 1,
            availability: "available",
            message: null,
          },
        ],
      },
      repositories: {
        roots: [
          {
            rootId: "root-a",
            state: "repository",
            branch: "main",
            changes: [
              {
                resource: { rootId: "root-a", relativePath: "same.txt" },
                indexStatus: "unchanged",
                worktreeStatus: "modified",
                additions: 1,
                deletions: 0,
              },
            ],
            truncated: false,
            elapsedMs: 1,
            message: null,
          },
          {
            rootId: "root-b",
            state: "repository",
            branch: "main",
            changes: [
              {
                resource: { rootId: "root-b", relativePath: "same.txt" },
                indexStatus: "modified",
                worktreeStatus: "modified",
                additions: 2,
                deletions: 1,
              },
            ],
            truncated: false,
            elapsedMs: 1,
            message: null,
          },
        ],
        truncated: false,
        elapsedMs: 2,
      },
      mutateRepositoryFile,
    });

    render(<RightSidebar compact={false} />);
    fireEvent.click(
      screen.getByRole("button", { name: "Stage same.txt in Alpha" }),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "Unstage same.txt in Beta" }),
    );

    expect(mutateRepositoryFile).toHaveBeenNthCalledWith(
      1,
      { rootId: "root-a", relativePath: "same.txt" },
      "stage",
    );
    expect(mutateRepositoryFile).toHaveBeenNthCalledWith(
      2,
      { rootId: "root-b", relativePath: "same.txt" },
      "unstage",
    );
  });

  it("requires an accessible inline confirmation before discarding one safe worktree change", async () => {
    const mutateRepositoryFile = vi.fn(async () => true);
    useWorkbenchStore.setState({
      sidebarOpen: true,
      sidebarView: "sourceControl",
      project: {
        id: "project-a",
        name: "A",
        roots: [
          {
            id: "root-a",
            name: "Alpha",
            ordinal: 0,
            availability: "available",
            message: null,
          },
        ],
      },
      repositories: {
        roots: [
          {
            rootId: "root-a",
            state: "repository",
            branch: "main",
            changes: [
              {
                resource: { rootId: "root-a", relativePath: "partial.txt" },
                originalResource: null,
                indexStatus: "modified",
                worktreeStatus: "modified",
                additions: 1,
                deletions: 1,
              },
              {
                resource: { rootId: "root-a", relativePath: "deleted.txt" },
                indexStatus: "unchanged",
                worktreeStatus: "deleted",
                additions: 0,
                deletions: 2,
              },
              {
                resource: { rootId: "root-a", relativePath: "type.txt" },
                indexStatus: "unchanged",
                worktreeStatus: "typeChanged",
                additions: null,
                deletions: null,
              },
              {
                resource: { rootId: "root-a", relativePath: "untracked.txt" },
                indexStatus: "unchanged",
                worktreeStatus: "untracked",
                additions: null,
                deletions: null,
              },
              {
                resource: { rootId: "root-a", relativePath: "renamed.txt" },
                originalResource: {
                  rootId: "root-a",
                  relativePath: "before.txt",
                },
                indexStatus: "renamed",
                worktreeStatus: "modified",
                additions: 0,
                deletions: 0,
              },
              {
                resource: { rootId: "root-a", relativePath: "conflict.txt" },
                indexStatus: "conflicted",
                worktreeStatus: "conflicted",
                additions: null,
                deletions: null,
              },
            ],
            truncated: false,
            elapsedMs: 1,
            message: null,
          },
        ],
        truncated: false,
        elapsedMs: 1,
      },
      mutateRepositoryFile,
    });

    render(<RightSidebar compact={false} />);
    const discardButton = () =>
      screen.getByRole("button", {
        name: "Discard unstaged changes to partial.txt in Alpha",
      });
    const discard = discardButton();
    expect(
      screen.getByRole("button", {
        name: "Discard unstaged changes to deleted.txt in Alpha",
      }),
    ).toBeEnabled();
    expect(
      screen.getByRole("button", {
        name: "Discard unstaged changes to type.txt in Alpha",
      }),
    ).toBeEnabled();
    expect(
      screen.queryByRole("button", {
        name: /Discard unstaged changes to untracked/,
      }),
    ).toBeNull();
    expect(
      screen.queryByRole("button", {
        name: /Discard unstaged changes to renamed/,
      }),
    ).toBeNull();
    expect(
      screen.queryByRole("button", {
        name: /Discard unstaged changes to conflict/,
      }),
    ).toBeNull();

    fireEvent.click(discard);
    expect(mutateRepositoryFile).not.toHaveBeenCalled();
    expect(
      screen.getByText(
        "Discard unstaged changes to partial.txt in Alpha? This cannot be undone.",
      ),
    ).toBeInTheDocument();
    const confirm = screen.getByRole("button", {
      name: "Confirm discard of partial.txt in Alpha",
    });
    const cancel = screen.getByRole("button", {
      name: "Cancel discard of partial.txt in Alpha",
    });
    expect(cancel).toHaveFocus();
    expect(confirm).toHaveAccessibleDescription(
      "Discard unstaged changes to partial.txt in Alpha? This cannot be undone.",
    );
    fireEvent.click(cancel);
    expect(screen.queryByText(/This cannot be undone/)).toBeNull();
    await vi.waitFor(() => expect(discardButton()).toHaveFocus());

    fireEvent.click(discardButton());
    fireEvent.keyDown(
      screen.getByRole("group", {
        name: "Confirm discard of partial.txt in Alpha",
      }),
      { key: "Escape" },
    );
    expect(screen.queryByText(/This cannot be undone/)).toBeNull();
    await vi.waitFor(() => expect(discardButton()).toHaveFocus());

    fireEvent.click(
      screen.getByRole("button", {
        name: "Discard unstaged changes to partial.txt in Alpha",
      }),
    );
    fireEvent.click(
      screen.getByRole("button", {
        name: "Confirm discard of partial.txt in Alpha",
      }),
    );
    expect(mutateRepositoryFile).toHaveBeenCalledWith(
      { rootId: "root-a", relativePath: "partial.txt" },
      "discard",
      true,
    );
  });

  it("disables mutation controls during mutations and Project transitions", () => {
    const resource = { rootId: "root-a", relativePath: "file.txt" };
    useWorkbenchStore.setState({
      sidebarOpen: true,
      sidebarView: "sourceControl",
      project: {
        id: "project-a",
        name: "A",
        roots: [
          {
            id: "root-a",
            name: "Alpha",
            ordinal: 0,
            availability: "available",
            message: null,
          },
        ],
      },
      repositories: {
        roots: [
          {
            rootId: "root-a",
            state: "repository",
            branch: "main",
            changes: [
              {
                resource,
                indexStatus: "unchanged",
                worktreeStatus: "modified",
                additions: 1,
                deletions: 0,
              },
            ],
            truncated: false,
            elapsedMs: 1,
            message: null,
          },
        ],
        truncated: false,
        elapsedMs: 1,
      },
      repositoryMutation: { resource, action: "stage" },
    });

    render(<RightSidebar compact={false} />);
    const stage = screen.getByRole("button", {
      name: "Stage file.txt in Alpha",
    });
    const refresh = screen.getByRole("button", {
      name: "Refresh Source Control",
    });
    expect(stage).toBeDisabled();
    expect(refresh).toBeDisabled();

    act(() => {
      useWorkbenchStore.setState({
        repositoryMutation: null,
        projectTransitioning: true,
      });
    });
    expect(stage).toBeDisabled();
    expect(refresh).toBeDisabled();
  });

  it.each([false, true])(
    "does not offer stage, unstage, or discard for conflicted files (truncated: %s)",
    (truncated) => {
      useWorkbenchStore.setState({
        sidebarOpen: true,
        sidebarView: "sourceControl",
        project: {
          id: "project-a",
          name: "A",
          roots: [
            {
              id: "root-a",
              name: "Alpha",
              ordinal: 0,
              availability: "available",
              message: null,
            },
          ],
        },
        repositories: {
          roots: [
            {
              rootId: "root-a",
              state: "repository",
              branch: "main",
              changes: [
                {
                  resource: { rootId: "root-a", relativePath: "conflict.txt" },
                  indexStatus: "conflicted",
                  worktreeStatus: "conflicted",
                  additions: null,
                  deletions: null,
                },
              ],
              truncated,
              elapsedMs: 1,
              message: null,
            },
          ],
          truncated: false,
          elapsedMs: 1,
        },
      });

      render(<RightSidebar compact={false} />);
      expect(
        screen.queryByRole("button", { name: /^(Stage|Unstage|Discard) / }),
      ).toBeNull();
      expect(
        document.querySelectorAll(".source-change__row-actions button"),
      ).toHaveLength(1);
      expect(screen.queryByText("Staged Changes")).not.toBeInTheDocument();
      fireEvent.click(
        screen.getByRole("button", { name: "More Source Control Actions" }),
      );
      expect(
        screen.getByRole("menu", { name: "Source Control actions" }),
      ).toBeVisible();
      expect(
        screen.queryByRole("menuitem", { name: /^(Stage|Unstage|Discard) / }),
      ).not.toBeInTheDocument();
      expect(screen.getByText("Conflicts")).toBeInTheDocument();
      expect(screen.getByText("Conflict")).toBeInTheDocument();
      expect(
        screen.getByRole("button", {
          name: "Keep ours for conflict.txt in Alpha",
        }),
      ).toBeInTheDocument();
      expect(
        screen.getByRole("button", {
          name: "Keep theirs for conflict.txt in Alpha",
        }),
      ).toBeInTheDocument();
    },
  );
});
