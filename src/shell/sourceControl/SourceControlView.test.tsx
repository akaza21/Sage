import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeAll, expect, it, onTestFinished, vi } from "vitest";

import { useWorkbenchStore } from "../../app/store";
import type {
  RepositoryRef,
  RootRepositoryStatus,
} from "../../domain/repository";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";
import { desktop } from "../../services/desktop";
import { PickerOption } from "../../ui/PickerOption";
import { preloadSearchablePicker } from "../../ui/searchablePickerLoad";
import { SourceControlView } from "./SourceControlView";

// The open list is loaded long before a person opens a picker.
beforeAll(() => preloadSearchablePicker());

const initialState = useWorkbenchStore.getState();
const rootRepository: RepositoryRef = { rootId: "root-a", relativePath: "" };
const nestedRepository: RepositoryRef = {
  rootId: "root-a",
  relativePath: "packages/tool",
};
const rootStatus: RootRepositoryStatus = {
  rootId: "root-a",
  state: "repository",
  branch: "main",
  branches: ["main", "topic"],
  branchesTruncated: false,
  recentCommits: [
    {
      sha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      subject: "second",
    },
    {
      sha: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
      subject: "first",
    },
  ],
  recentCommitsTruncated: false,
  remotes: ["origin", "upstream"],
  remotesTruncated: false,
  changes: [],
  truncated: false,
  elapsedMs: 1,
  message: null,
};
const nestedStatus: RootRepositoryStatus = {
  ...rootStatus,
  changes: [
    {
      resource: { rootId: "root-a", relativePath: "packages/tool/src/app.ts" },
      indexStatus: "modified",
      worktreeStatus: "modified",
      additions: 1,
      deletions: 0,
    },
  ],
};

it("does not reannounce a failed stage when switching repositories and back", async () => {
  const resource = { rootId: "root-a", relativePath: "src/app.ts" };
  const otherRepository = { rootId: "root-b", relativePath: "" };
  const failedRoot: RootRepositoryStatus = {
    ...rootStatus,
    changes: [
      {
        resource,
        indexStatus: "unchanged",
        worktreeStatus: "modified",
        additions: 1,
        deletions: 0,
      },
    ],
  };
  useWorkbenchStore.setState({
    project: {
      id: "project-a",
      name: "A",
      roots: ["root-a", "root-b"].map((id, ordinal) => ({
        id,
        name: id,
        ordinal,
        availability: "available" as const,
        message: null,
      })),
    },
    repositories: {
      roots: [failedRoot, { ...rootStatus, rootId: "root-b" }],
      truncated: false,
      elapsedMs: 1,
    },
    repositoryRefs: [rootRepository, otherRepository],
    selectedRepository: rootRepository,
    selectedRepositoryStatus: failedRoot,
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "ready",
    loadRepositoryInventory: async () => undefined,
  });
  vi.spyOn(desktop, "mutateGitFile").mockRejectedValue(
    new Error("Git index is locked"),
  );
  const { container } = render(<SourceControlView />);
  fireEvent.click(
    screen.getByRole("button", { name: "Stage src/app.ts in root-a" }),
  );
  const failure = await screen.findByRole("alert");
  expect(failure).toHaveTextContent(
    "Source Control could not stage src/app.ts.",
  );
  expect(failure).toHaveAttribute("aria-live", "assertive");
  fireEvent.click(within(failure).getByRole("button", { name: "Details" }));
  for (const repository of [otherRepository, rootRepository]) {
    fireEvent.click(screen.getByRole("button", { name: "Select repository" }));
    fireEvent.click(
      await screen.findByRole("option", {
        name: new RegExp(`^${repository.rootId}`),
      }),
    );
    await waitFor(() =>
      expect(useWorkbenchStore.getState().selectedRepository).toEqual(
        repository,
      ),
    );
    // The same live-region node and its expanded diagnostics survive selection;
    // a newly inserted alert would announce this old failure again.
    expect(screen.getAllByRole("alert")).toHaveLength(1);
    expect(screen.getByRole("alert")).toBe(failure);
    expect(failure).toBeVisible();
    expect(failure).toHaveTextContent("Git index is locked");
    expect(container.querySelectorAll('[aria-live="assertive"]')).toHaveLength(
      1,
    );
  }
});

afterEach(() => {
  useWorkbenchStore.setState(initialState, true);
});

it("retries inventory discovery after a project transition and clears stale selection", async () => {
  const repository = getWorkbenchPorts().repository;
  const freshRoot: RepositoryRef = { rootId: "root-b", relativePath: "" };
  const discover = vi
    .spyOn(repository, "discoverProjectRepositories")
    .mockResolvedValue({
      projectId: "project-b",
      transitionEpoch: 1,
      refs: [freshRoot],
      truncated: false,
    });

  useWorkbenchStore.setState({
    phase: "ready",
    project: {
      id: "project-b",
      name: "B",
      roots: [
        {
          id: "root-b",
          name: "Root B",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    projectGeneration: 1,
    nativeTransitionEpoch: 1,
    projectTransitioning: true,
    repositoryInventoryPhase: "ready",
    repositoryInventoryProjectScope: "project-a\u00000\u00000",
    repositoryRefs: [rootRepository],
    selectedRepository: rootRepository,
    selectedRepositoryStatus: rootStatus,
    repositoryStatusPhase: "ready",
  });

  render(<SourceControlView />);

  await waitFor(() => {
    expect(useWorkbenchStore.getState().selectedRepository).toBeNull();
    expect(useWorkbenchStore.getState().repositoryRefs).toEqual([]);
  });
  expect(discover).not.toHaveBeenCalled();

  useWorkbenchStore.setState({ projectTransitioning: false });

  await waitFor(() =>
    expect(discover).toHaveBeenCalledWith(
      expect.objectContaining({
        projectId: "project-b",
        projectGeneration: 1,
        expectedTransitionEpoch: 1,
      }),
    ),
  );
  await waitFor(() => {
    expect(useWorkbenchStore.getState().selectedRepository).toEqual(freshRoot);
  });
});

it("uses disambiguated project-root labels for repository options", () => {
  // Count renders of the production option through its memoised render
  // function, so React's own memo bail-out decides what is counted.
  const memoised = PickerOption as unknown as {
    type: (props: object) => unknown;
  };
  const renders = vi.spyOn(memoised, "type");
  onTestFinished(() => renders.mockRestore());
  useWorkbenchStore.setState({
    project: {
      id: "project-a",
      name: "A",
      roots: [
        {
          id: "root-a",
          name: "Workspace",
          ordinal: 0,
          availability: "available",
          message: null,
        },
        {
          id: "root-b",
          name: "Workspace",
          ordinal: 1,
          availability: "available",
          message: null,
        },
      ],
    },
    repositories: { roots: [], truncated: false, elapsedMs: 1 },
    repositoryInventoryProjectScope: "project-a\u00000\u00000",
    repositoryRefs: [
      { rootId: "root-a", relativePath: "packages/tool" },
      { rootId: "root-b", relativePath: "packages/tool" },
    ],
    selectedRepository: { rootId: "root-a", relativePath: "packages/tool" },
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "ready",
    loadRepositoryInventory: vi.fn(async () => undefined),
  });

  render(<SourceControlView />);

  fireEvent.click(screen.getByRole("button", { name: "Select repository" }));

  expect(
    screen.getByRole("option", { name: "Workspace (root 1) — packages/tool" }),
  ).toBeInTheDocument();
  expect(
    screen.getByRole("option", { name: "Workspace (root 2) — packages/tool" }),
  ).toBeInTheDocument();

  renders.mockClear();
  act(() => {
    useWorkbenchStore.setState({
      selectedResource: { rootId: "root-a", relativePath: "unrelated.ts" },
    });
  });
  expect(renders).not.toHaveBeenCalled();

  const picker = screen.getByRole("combobox", { name: "Select repository" });
  fireEvent.keyDown(picker, { key: "ArrowDown" });
  expect(renders).toHaveBeenCalledTimes(1);
  fireEvent.keyDown(picker, { key: "ArrowDown" });
  expect(renders).toHaveBeenCalledTimes(3);
});

it("projects repository loading, empty, and error states through ResourceStateNotice", () => {
  useWorkbenchStore.setState({
    repositoryRefs: [],
    repositoryInventoryPhase: "idle",
    repositoryStatusPhase: "ready",
    loadRepositoryInventory: vi.fn(async () => undefined),
  });
  const { rerender } = render(<SourceControlView />);
  expect(screen.queryByText("No repositories found")).not.toBeInTheDocument();

  useWorkbenchStore.setState({ repositoryInventoryPhase: "loading" });
  rerender(<SourceControlView />);
  expect(screen.getByRole("status")).toHaveTextContent(
    "Loading repository status",
  );

  useWorkbenchStore.setState({ repositoryInventoryPhase: "ready" });
  rerender(<SourceControlView />);
  expect(screen.getByRole("status")).toHaveTextContent("No repositories found");

  useWorkbenchStore.setState({
    repositoryInventoryError: "Could not refresh repository inventory.",
  });
  rerender(<SourceControlView />);
  expect(screen.getByRole("alert")).toHaveTextContent(
    "Repository status is unavailable.",
  );
  fireEvent.click(screen.getByRole("button", { name: "Details" }));
  expect(screen.getByRole("alert")).toHaveTextContent(
    "Could not refresh repository inventory.",
  );

  useWorkbenchStore.setState({
    repositoryInventoryError: null,
    repositoryRefs: [rootRepository],
    selectedRepository: rootRepository,
    repositoryInventoryPhase: "ready",
  });
  rerender(<SourceControlView />);
  expect(
    screen.queryByRole("button", { name: "Select repository" }),
  ).not.toBeInTheDocument();
  expect(screen.queryByText("No repositories found")).not.toBeInTheDocument();
});

it("does not say no repositories were found above a listed repository", () => {
  useWorkbenchStore.setState({
    project: {
      id: "project-a",
      name: "A",
      roots: [
        {
          id: "root-a",
          name: "Root A",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    repositories: {
      roots: [{ ...rootStatus, upstream: null, ahead: 0, behind: 0 }],
      truncated: false,
      elapsedMs: 1,
    },
    repositoryRefs: [],
    selectedRepository: null,
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "ready",
    loadRepositoryInventory: vi.fn(async () => undefined),
  });
  render(<SourceControlView />);
  expect(screen.queryByText("No repositories found")).toBeNull();
  expect(
    screen.getByRole("group", { name: "Changes in Root A" }),
  ).toBeVisible();
});

it("shows native-proven identity and dispatches the selected publish action", async () => {
  const pushRemote = vi.fn(async () => true);
  useWorkbenchStore.setState({
    project: {
      id: "project-a",
      name: "A",
      roots: [
        {
          id: "root-a",
          name: "Root A",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    repositories: {
      roots: [{ ...rootStatus, upstream: null, ahead: 0, behind: 0 }],
      truncated: false,
      elapsedMs: 1,
    },
    repositoryRefs: [rootRepository],
    selectedRepository: rootRepository,
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "ready",
    loadRepositoryInventory: vi.fn(async () => undefined),
    pushRemote,
  });
  render(<SourceControlView />);
  expect(
    screen.getByRole("group", {
      name: "Changes in Root A",
    }),
  ).toBeVisible();
  expect(
    screen.getByRole("group", { name: "Changes in Root A" }),
  ).toBeVisible();
  expect(screen.queryByTitle("No upstream · 0 ahead, 0 behind")).toBeNull();
  expect(screen.queryByText("No upstream")).toBeNull();
  expect(
    screen.getByRole("form", {
      name: "Commit staged changes in Root A",
    }),
  ).toBeVisible();
  fireEvent.click(screen.getByRole("button", { name: "Publish Branch" }));
  await waitFor(() =>
    expect(pushRemote).toHaveBeenCalledWith("root-a", "origin"),
  );
});

it("dispatches Pull for the native-proven behind primary action", async () => {
  const pullRepository = vi.fn(async () => true);
  useWorkbenchStore.setState({
    project: {
      id: "project-a",
      name: "A",
      roots: [
        {
          id: "root-a",
          name: "Root A",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    repositories: {
      roots: [
        {
          ...rootStatus,
          upstream: "origin/main",
          ahead: 0,
          behind: 1,
          changes: [],
          truncated: false,
        },
      ],
      truncated: false,
      elapsedMs: 1,
    },
    repositoryRefs: [rootRepository],
    selectedRepository: rootRepository,
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "ready",
    loadRepositoryInventory: vi.fn(async () => undefined),
    pullRepository,
  });
  render(<SourceControlView />);

  expect(
    screen.getByRole("form", {
      name: "Commit staged changes in Root A",
    }),
  ).toBeVisible();
  fireEvent.click(screen.getByRole("button", { name: "Pull" }));
  await waitFor(() => expect(pullRepository).toHaveBeenCalledWith("root-a"));
});

it("dispatches Push to the remote proven by the current upstream", async () => {
  const pushRemote = vi.fn(async () => true);
  useWorkbenchStore.setState({
    project: {
      id: "project-a",
      name: "A",
      roots: [
        {
          id: "root-a",
          name: "Root A",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    repositories: {
      roots: [
        { ...rootStatus, upstream: "upstream/main", ahead: 2, behind: 0 },
      ],
      truncated: false,
      elapsedMs: 1,
    },
    repositoryRefs: [rootRepository],
    selectedRepository: rootRepository,
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "ready",
    loadRepositoryInventory: vi.fn(async () => undefined),
    pushRemote,
  });
  render(<SourceControlView />);

  expect(screen.queryByText("↑2 ↓0")).toBeNull();
  expect(
    screen.getByRole("form", {
      name: "Commit staged changes in Root A",
    }),
  ).toBeVisible();
  fireEvent.click(screen.getByRole("button", { name: "Push" }));
  await waitFor(() =>
    expect(pushRemote).toHaveBeenCalledWith("root-a", "upstream"),
  );
});

it("explains why a diverged branch cannot be synced automatically", () => {
  const reason =
    "This branch has diverged from its upstream. Sage cannot yet choose a merge or rebase safely.";
  useWorkbenchStore.setState({
    project: {
      id: "project-a",
      name: "A",
      roots: [
        {
          id: "root-a",
          name: "Root A",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    repositories: {
      roots: [{ ...rootStatus, upstream: "origin/main", ahead: 2, behind: 1 }],
      truncated: false,
      elapsedMs: 1,
    },
    repositoryRefs: [rootRepository],
    selectedRepository: rootRepository,
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "ready",
    loadRepositoryInventory: vi.fn(async () => undefined),
  });
  render(<SourceControlView />);

  const sync = screen.getByRole("button", { name: "Sync Changes" });
  expect(sync).toBeDisabled();
  expect(sync).toHaveAccessibleDescription(reason);
  expect(screen.getByText(reason)).toBeVisible();
  expect(
    screen.getByRole("form", {
      name: "Commit staged changes in Root A",
    }),
  ).toBeVisible();
});

it("selects a nested repository, opens its Diff, and offers no mutations", async () => {
  const selectRepository = vi.fn(async (repository: RepositoryRef) => {
    useWorkbenchStore.setState({
      selectedRepository: repository,
      selectedRepositoryStatus: nestedStatus,
    });
  });
  const openDiff = vi.fn(async () => undefined);

  useWorkbenchStore.setState({
    project: {
      id: "project-a",
      name: "A",
      roots: [
        {
          id: "root-a",
          name: "Root A",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    repositories: { roots: [rootStatus], truncated: false, elapsedMs: 1 },
    repositoryRefs: [rootRepository, nestedRepository],
    selectedRepository: rootRepository,
    selectedRepositoryStatus: rootStatus,
    selectedResource: nestedStatus.changes[0].resource,
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "ready",
    loadRepositoryInventory: vi.fn(async () => undefined),
    selectRepository,
    openDiff,
    mutateRepositoryFile: vi.fn(async () => true),
  });

  render(<SourceControlView />);

  fireEvent.click(screen.getByRole("button", { name: "Select repository" }));
  const repositoryPicker = screen.getByRole("combobox", {
    name: "Select repository",
  });
  fireEvent.keyDown(repositoryPicker, { key: "ArrowDown" });
  fireEvent.keyDown(repositoryPicker, { key: "ArrowDown" });
  fireEvent.keyDown(repositoryPicker, { key: "Enter" });

  await waitFor(() =>
    expect(selectRepository).toHaveBeenCalledWith(nestedRepository),
  );

  const selectedChange = screen.getAllByRole("button", {
    name: "Open diff for packages/tool/src/app.ts",
  })[0];
  expect(selectedChange).toHaveAttribute("aria-current", "true");
  fireEvent.click(selectedChange);

  expect(openDiff).toHaveBeenCalledWith(
    nestedStatus.changes[0].resource,
    nestedRepository,
  );
  expect(
    screen.queryByRole("button", {
      name: "Unstage packages/tool/src/app.ts in Root A",
    }),
  ).toBeNull();
  expect(
    screen.queryByRole("button", {
      name: "Stage packages/tool/src/app.ts in Root A",
    }),
  ).toBeNull();
  expect(
    screen.queryByRole("button", {
      name: "Discard unstaged changes to packages/tool/src/app.ts in Root A",
    }),
  ).toBeNull();
});

it("does not show root changes while nested status is loading", () => {
  useWorkbenchStore.setState({
    project: {
      id: "project-a",
      name: "A",
      roots: [
        {
          id: "root-a",
          name: "Root A",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    repositories: {
      roots: [
        {
          ...rootStatus,
          changes: [
            {
              resource: { rootId: "root-a", relativePath: "root-only.ts" },
              indexStatus: "modified",
              worktreeStatus: "modified",
              additions: 1,
              deletions: 0,
            },
          ],
        },
      ],
      truncated: false,
      elapsedMs: 1,
    },
    repositoryRefs: [rootRepository, nestedRepository],
    selectedRepository: nestedRepository,
    selectedRepositoryStatus: null,
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "loading",
    loadRepositoryInventory: vi.fn(async () => undefined),
  });

  render(<SourceControlView />);

  expect(
    screen.queryByRole("button", { name: "Open diff for root-only.ts" }),
  ).toBeNull();
});

it("does not mark a local branch current while HEAD is detached", async () => {
  const detached: RootRepositoryStatus = {
    ...rootStatus,
    branch: "01234567 (detached)",
  };
  useWorkbenchStore.setState({
    project: {
      id: "project-a",
      name: "A",
      roots: [
        {
          id: "root-a",
          name: "Root A",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    repositories: { roots: [detached], truncated: false, elapsedMs: 1 },
    repositoryRefs: [rootRepository],
    selectedRepository: rootRepository,
    selectedRepositoryStatus: detached,
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "ready",
    loadRepositoryInventory: vi.fn(async () => undefined),
  });

  render(<SourceControlView />);
  fireEvent.click(
    screen.getByRole("button", { name: "More Source Control Actions" }),
  );
  fireEvent.click(
    await screen.findByRole("menuitem", { name: "Switch branch in Root A" }),
  );

  const list = screen.getByRole("listbox", { name: "Switch branch in Root A" });
  expect(list).toHaveTextContent("main");
  expect(list).toHaveTextContent("topic");
  expect(list).not.toHaveTextContent("(current)");
});

it("lists local branches and marks the current named branch", async () => {
  useWorkbenchStore.setState({
    project: {
      id: "project-a",
      name: "A",
      roots: [
        {
          id: "root-a",
          name: "Root A",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    repositories: { roots: [rootStatus], truncated: false, elapsedMs: 1 },
    repositoryRefs: [rootRepository],
    selectedRepository: rootRepository,
    selectedRepositoryStatus: rootStatus,
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "ready",
    loadRepositoryInventory: vi.fn(async () => undefined),
  });

  render(<SourceControlView />);
  fireEvent.click(
    screen.getByRole("button", { name: "More Source Control Actions" }),
  );
  fireEvent.click(
    await screen.findByRole("menuitem", { name: "Switch branch in Root A" }),
  );

  const list = screen.getByRole("listbox", { name: "Switch branch in Root A" });
  expect(
    within(list).getByRole("option", { name: "main (current)" }),
  ).toHaveAttribute("aria-selected", "true");
  expect(list).toHaveTextContent("topic");
  expect(list).not.toHaveTextContent("topic (current)");
});

it("lists recent commits newest first with a shortened SHA", async () => {
  useWorkbenchStore.setState({
    project: {
      id: "project-a",
      name: "A",
      roots: [
        {
          id: "root-a",
          name: "Root A",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    repositories: { roots: [rootStatus], truncated: false, elapsedMs: 1 },
    repositoryRefs: [rootRepository],
    selectedRepository: rootRepository,
    selectedRepositoryStatus: rootStatus,
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "ready",
    loadRepositoryInventory: vi.fn(async () => undefined),
  });

  render(<SourceControlView />);

  fireEvent.click(
    screen.getByRole("button", { name: "More Source Control Actions" }),
  );
  fireEvent.click(screen.getByRole("menuitem", { name: "Recent commits…" }));
  const list = await screen.findByRole("list", {
    name: "Recent commits in Root A",
  });
  expect(list.querySelectorAll(".source-commit__sha")[0]).toHaveTextContent(
    "aaaaaaa",
  );
  expect(list.querySelectorAll(".source-commit__subject")[0]).toHaveTextContent(
    "second",
  );
  expect(list.querySelectorAll(".source-commit__sha")[1]).toHaveTextContent(
    "bbbbbbb",
  );
  expect(list).not.toHaveTextContent(
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  );
  fireEvent.keyDown(list, { key: "Escape" });
  fireEvent.click(
    screen.getByRole("button", { name: "More Source Control Actions" }),
  );
  const menu = screen.getByRole("menu", { name: "Source Control actions" });
  expect(
    within(menu).getByRole("menuitem", { name: "Fetch origin" }),
  ).toBeVisible();
  expect(
    within(menu).getByRole("menuitem", { name: "Push upstream" }),
  ).toBeVisible();
  expect(menu).not.toHaveTextContent("http");
  expect(menu).not.toHaveTextContent(".git");
});

it("places the commit control before change groups without inline branch forms", () => {
  const stagedStatus: RootRepositoryStatus = {
    ...rootStatus,
    changes: [
      {
        resource: { rootId: "root-a", relativePath: "src/app.ts" },
        indexStatus: "modified",
        worktreeStatus: "unchanged",
        additions: 1,
        deletions: 0,
      },
    ],
  };
  useWorkbenchStore.setState({
    project: {
      id: "project-a",
      name: "A",
      roots: [
        {
          id: "root-a",
          name: "Root A",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    repositories: { roots: [stagedStatus], truncated: false, elapsedMs: 1 },
    repositoryRefs: [rootRepository],
    selectedRepository: rootRepository,
    selectedRepositoryStatus: stagedStatus,
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "ready",
    loadRepositoryInventory: vi.fn(async () => undefined),
  });

  render(<SourceControlView />);

  const commitControl = screen.getByRole("form", {
    name: "Commit staged changes in Root A",
  });
  const staged = screen.getByText("Staged Changes");
  expect(
    commitControl.compareDocumentPosition(staged) &
      Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
  expect(
    screen.queryByRole("form", { name: "New branch in Root A" }),
  ).toBeNull();
  expect(screen.queryByText("Branches")).toBeNull();
});

it("distinguishes repository errors from loading and informational states", () => {
  useWorkbenchStore.setState({
    project: {
      id: "project-a",
      name: "A",
      roots: [
        {
          id: "root-a",
          name: "Root A",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    repositories: { roots: [rootStatus], truncated: false, elapsedMs: 1 },
    repositoryRefs: [rootRepository],
    selectedRepository: rootRepository,
    selectedRepositoryStatus: rootStatus,
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "ready",
    repositoryInventoryError: "Repository inventory failed.",
    repositoryCheckoutError: {
      rootId: "root-a",
      branch: "topic",
      kind: "failed",
      message: "Checkout failed.",
    },
    loadRepositoryInventory: vi.fn(async () => undefined),
  });

  render(<SourceControlView />);

  expect(screen.getAllByRole("alert")).toHaveLength(2);
  const inventory = screen
    .getAllByRole("alert")
    .find((notice) =>
      notice.textContent?.includes("Repository status is unavailable"),
    )!;
  expect(inventory).toHaveClass("notice--blocking");
  fireEvent.click(within(inventory).getByRole("button", { name: "Details" }));
  expect(inventory).toHaveTextContent("Repository inventory failed.");
  expect(screen.getByText("Checkout failed.")).toHaveClass("sidebar__error");
});

it("explains a failed Git file action once, above its repository", () => {
  useWorkbenchStore.setState({
    project: {
      id: "project-a",
      name: "A",
      roots: [
        {
          id: "root-a",
          name: "Root A",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    repositories: { roots: [rootStatus], truncated: false, elapsedMs: 1 },
    repositoryRefs: [rootRepository],
    selectedRepository: rootRepository,
    selectedRepositoryStatus: rootStatus,
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "ready",
    repositoryMutationError: {
      resource: { rootId: "root-a", relativePath: "src/file.txt" },
      action: "stage",
      kind: "effectUnknown",
      message: "Git exited before reporting",
    },
    loadRepositoryInventory: vi.fn(async () => undefined),
  });

  const { container } = render(<SourceControlView />);

  const failure = screen.getByRole("alert");
  expect(failure).toHaveTextContent(
    "Source Control could not confirm stage for src/file.txt.",
  );
  expect(failure.closest(".source-root")).toBeNull();
  expect(
    failure.compareDocumentPosition(container.querySelector(".source-root")!) &
      Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
  expect(
    container.querySelectorAll(
      "[data-notice-identity^='repository-mutation:']",
    ),
  ).toHaveLength(1);
  fireEvent.click(within(failure).getByRole("button", { name: "Details" }));
  expect(screen.getAllByText("Git exited before reporting")).toHaveLength(1);
});

it("explains a failed Git file action once even when its repository is filtered out", () => {
  const otherRepository: RepositoryRef = { rootId: "root-b", relativePath: "" };
  const otherStatus: RootRepositoryStatus = { ...rootStatus, rootId: "root-b" };
  useWorkbenchStore.setState({
    project: {
      id: "project-a",
      name: "A",
      roots: [
        {
          id: "root-a",
          name: "Root A",
          ordinal: 0,
          availability: "available",
          message: null,
        },
        {
          id: "root-b",
          name: "Root B",
          ordinal: 1,
          availability: "available",
          message: null,
        },
      ],
    },
    repositories: {
      roots: [rootStatus, otherStatus],
      truncated: false,
      elapsedMs: 1,
    },
    repositoryRefs: [rootRepository, otherRepository],
    selectedRepository: otherRepository,
    selectedRepositoryStatus: otherStatus,
    repositoryInventoryPhase: "ready",
    repositoryStatusPhase: "ready",
    repositoryMutationError: {
      resource: { rootId: "root-a", relativePath: "src/file.txt" },
      action: "unstage",
      kind: "failed",
      message: "Git exited 128",
    },
    loadRepositoryInventory: vi.fn(async () => undefined),
  });

  const { container } = render(<SourceControlView />);

  const notices = container.querySelectorAll(
    "[data-notice-identity^='repository-mutation:']",
  );
  expect(notices).toHaveLength(1);
  expect(notices[0]!.closest(".source-root")).toBeNull();
  expect(container.querySelectorAll(".source-root")).toHaveLength(1);
  expect(notices[0]).toHaveTextContent(
    "Source Control could not unstage src/file.txt.",
  );
});
