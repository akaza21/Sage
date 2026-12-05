import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  FileChange,
  GitFileMutationResult,
  ProjectRepositoryStatus,
} from "../domain/workbench";
import { desktop } from "../services/desktop";
import { useWorkbenchStore } from "./store";

const initial = useWorkbenchStore.getState();

function makeRepo(changes: FileChange[]): ProjectRepositoryStatus {
  return {
    truncated: false,
    elapsedMs: 12,
    roots: [
      {
        rootId: "root-a",
        state: "repository",
        branch: "main",
        changes,
        truncated: false,
        elapsedMs: 12,
        message: null,
      },
    ],
  };
}

describe("optimistic stage/unstage UI (C6)", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    useWorkbenchStore.setState(initial, true);
  });

  it("stages 41 files optimistically before IPC resolves and rolls back on failure", async () => {
    const changes: FileChange[] = Array.from({ length: 41 }, (_, i) => ({
      resource: { rootId: "root-a", relativePath: `src/file-${i}.ts` },
      indexStatus: "unchanged",
      worktreeStatus: "modified",
      additions: 1,
      deletions: 0,
    }));
    const before = makeRepo(changes);
    useWorkbenchStore.setState({
      ...initial,
      project: {
        id: "proj-1",
        name: "Test",
        roots: [
          {
            id: "root-a",
            name: "repo",
            ordinal: 0,
            availability: "available",
            message: null,
          },
        ],
      },
      projectGeneration: 1,
      nativeTransitionEpoch: 1,
      repositories: before,
    });

    let rejectIpc!: (reason: Error) => void;
    vi.spyOn(desktop, "stageGitPaths").mockImplementation(
      () =>
        new Promise<GitFileMutationResult>((_resolve, reject) => {
          rejectIpc = reject;
        }),
    );

    const pending = useWorkbenchStore.getState().mutateRepositoryPaths(
      changes.map((c) => c.resource),
      "stage",
    );

    // Immediately (before IPC resolves), all 41 files appear staged.
    const optimistic =
      useWorkbenchStore.getState().repositories.roots[0]!.changes;
    expect(optimistic).toHaveLength(41);
    expect(
      optimistic.every(
        (c) => c.indexStatus === "modified" && c.worktreeStatus === "unchanged",
      ),
    ).toBe(true);

    // On IPC failure, UI rolls back cleanly to the previous authoritative state.
    rejectIpc(new Error("index.lock"));
    expect(await pending).toBe(false);
    const rolledBack =
      useWorkbenchStore.getState().repositories.roots[0]!.changes;
    expect(
      rolledBack.every(
        (c) => c.indexStatus === "unchanged" && c.worktreeStatus === "modified",
      ),
    ).toBe(true);
  });
});
